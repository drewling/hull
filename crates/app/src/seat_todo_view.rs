//! Compact presentation of the persisted plan shared by a seat and its project lead.

mod paging;
mod presentation;

use crate::theme::ActiveHullTheme as _;
use gpui::{
    Context, DismissEvent, EventEmitter, InteractiveElement, Render, ScrollHandle,
    StatefulInteractiveElement, Task, Window, div, prelude::*, px,
};
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::{Icon, h_flex};
use gpui_kit::{TestSupportExt, assets::IconName};
use hull_core::{AttentionReason, SeatAttention, TodoItem, TodoStatus};

use crate::{
    runtime_data::{RuntimeHostData, RuntimeProjectData},
    seat_view::SeatViewTarget,
    theme::{BODY_SIZE, CONTROL_RADIUS, ICON_SIZE_SM, META_SIZE, spacing},
};
use paging::{TodoPlanLoadState, TodoPlanPages};

const TODO_PLAN_ITEM_ROW_HEIGHT: f32 = 28.0;
const TODO_PLAN_SCROLL_MAX_HEIGHT: f32 = 300.0;
const WORK_PLAN_POPOVER_WIDTH: f32 = 272.0;
const WORK_PLAN_PANEL_RADIUS: f32 = 12.0;
const WORK_PLAN_ERROR_HEIGHT: f32 = 88.0;
const WORK_PLAN_RETRY_WIDTH: f32 = 144.0;
const WORK_PLAN_RETRY_HEIGHT: f32 = 28.0;
const SEAT_RECOVERY_STEP_TITLE: &str = "Resume work after seat recovery";
const SEAT_RECOVERY_SUMMARY: &str = "Waiting: this seat needs to be restarted";

pub(crate) struct SeatTodoView {
    data: RuntimeHostData,
    target: SeatViewTarget,
    state: TodoPlanLoadState,
    expanded: bool,
    plan_scroll: ScrollHandle,
    load_task: Option<Task<()>>,
    attention: SeatAttention,
}

impl EventEmitter<DismissEvent> for SeatTodoView {}

impl SeatTodoView {
    pub(crate) fn new(
        data: RuntimeHostData,
        target: SeatViewTarget,
        attention: SeatAttention,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut view = Self {
            data,
            target,
            state: TodoPlanLoadState::Loading,
            expanded: false,
            plan_scroll: ScrollHandle::new(),
            load_task: None,
            attention,
        };
        view.load(window, cx);
        view
    }

    pub(crate) fn set_target(
        &mut self,
        data: &RuntimeProjectData,
        seat: &hull_core::SeatView,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let target = SeatViewTarget {
            project: Some(data.project()),
            seat: seat.seat,
        };
        let attention = seat.attention;
        if self.target == target {
            if self.attention != attention {
                self.attention = attention;
                cx.notify();
            }
            return;
        }
        self.data = data.host_data();
        self.target = target;
        self.attention = attention;
        self.state = TodoPlanLoadState::Loading;
        self.expanded = false;
        self.plan_scroll = ScrollHandle::new();
        self.load(window, cx);
    }

    pub(crate) fn refresh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.load(window, cx);
    }

    fn schedule_plan_measurement(&self, window: &mut Window, cx: &mut Context<Self>) {
        if self.expanded
            && matches!(&self.state, TodoPlanLoadState::Ready(plan) if !plan.items.is_empty())
        {
            cx.on_next_frame(window, |_, window, cx| {
                cx.on_next_frame(window, |_, _, cx| cx.notify());
            });
        }
    }

    pub(crate) fn has_plan_trigger(&self) -> bool {
        !matches!(&self.state, TodoPlanLoadState::Ready(plan) if plan.items.is_empty())
    }

    fn render_popover_header(&self, cx: &mut Context<Self>) -> impl IntoElement {
        h_flex()
            .w_full()
            .h(px(crate::theme::CONTROL_HEIGHT))
            .items_center()
            .justify_between()
            .px(px(spacing::MD))
            .mt(px(spacing::XS))
            .mb(px(spacing::SM))
            .child(
                div()
                    .id("seat-work-plan-heading")
                    .text_size(px(BODY_SIZE))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(cx.hull_theme().text)
                    .child("Work plan")
                    .test_support(),
            )
            .child(
                Button::new("close-seat-work-plan")
                    .accessibility_label("Close work plan")
                    .tooltip("Close work plan")
                    .w(px(crate::theme::CONTROL_HEIGHT))
                    .h(px(crate::theme::CONTROL_HEIGHT))
                    .ghost()
                    .icon(IconName::X)
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(DismissEvent))),
            )
    }

    fn render_plan_error(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let message = match &self.state {
            TodoPlanLoadState::Failed(_) => "Couldn't load the work plan.",
            TodoPlanLoadState::Changed => "The saved plan changed. Load it again.",
            _ => "",
        };
        div()
            .w_full()
            .h(px(WORK_PLAN_ERROR_HEIGHT))
            .flex()
            .flex_col()
            .items_start()
            .gap(px(spacing::SM))
            .px(px(spacing::MD))
            .pt(px(spacing::SM))
            .child(
                div()
                    .id("seat-work-plan-error")
                    .text_size(px(META_SIZE))
                    .text_color(cx.hull_theme().text)
                    .role(gpui::Role::Status)
                    .child(message)
                    .test_support(),
            )
            .child(
                Button::new("refresh-seat-todo-plan")
                    .label("Retry")
                    .w(px(WORK_PLAN_RETRY_WIDTH))
                    .h(px(WORK_PLAN_RETRY_HEIGHT))
                    .rounded(px(CONTROL_RADIUS))
                    .primary()
                    .accessibility_label("Retry loading the work plan")
                    .on_click(cx.listener(|this, _, window, cx| this.load(window, cx))),
            )
    }

    fn render_expanded_plan(&self, cx: &mut Context<Self>) -> impl IntoElement {
        presentation::render_expanded_plan(self, cx)
    }
}

fn seat_needs_restart(attention: SeatAttention) -> bool {
    matches!(
        attention,
        SeatAttention::NeedsAttention {
            reason: AttentionReason::Stale
        }
    )
}

impl Render for SeatTodoView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.hull_theme();
        let mut panel = div()
            .id("seat-work-plan-panel")
            .w(px(WORK_PLAN_POPOVER_WIDTH))
            .max_h(px(TODO_PLAN_SCROLL_MAX_HEIGHT + 64.0))
            .flex()
            .flex_col()
            .rounded(px(WORK_PLAN_PANEL_RADIUS))
            .border_1()
            .border_color(theme.border)
            .bg(theme.surface)
            .text_color(theme.text)
            .child(self.render_popover_header(cx));
        panel = match &self.state {
            TodoPlanLoadState::Loading => panel.child(
                h_flex()
                    .w_full()
                    .items_center()
                    .gap(px(spacing::SM))
                    .px(px(spacing::MD))
                    .py(px(spacing::SM))
                    .child(crate::hull_spinner::hull_spinner(
                        crate::hull_spinner::HULL_SPINNER_INLINE_SIZE,
                        true,
                        cx,
                    ))
                    .text_size(px(META_SIZE))
                    .text_color(theme.text_muted)
                    .child("Loading work plan…"),
            ),
            TodoPlanLoadState::Failed(_) | TodoPlanLoadState::Changed => {
                panel.child(self.render_plan_error(cx))
            }
            TodoPlanLoadState::Ready(plan) if plan.items.is_empty() => panel,
            TodoPlanLoadState::Ready(plan) => {
                let (summary, _) = plan_summary(plan, seat_needs_restart(self.attention));
                panel
                    .child(
                        div()
                            .px(px(spacing::MD))
                            .pb(px(spacing::XS))
                            .text_size(px(META_SIZE))
                            .text_color(theme.text_muted)
                            .child(summary),
                    )
                    .child(self.render_expanded_plan(cx))
            }
        };
        panel
    }
}

fn is_seat_recovery_wait(item: &TodoItem, needs_restart: bool) -> bool {
    let title = item
        .title
        .strip_prefix("Blocked: ")
        .unwrap_or(item.title.as_str());
    let restart_reason = item
        .blocked_reason
        .as_deref()
        .is_some_and(|reason| reason.eq_ignore_ascii_case("The seat has not checked in"));
    item.blocked_reason.is_some()
        && title == SEAT_RECOVERY_STEP_TITLE
        && (needs_restart || !restart_reason)
}

fn plan_item_copy(item: &TodoItem, needs_restart: bool) -> (&str, Option<&str>) {
    if is_seat_recovery_wait(item, needs_restart) {
        (SEAT_RECOVERY_SUMMARY, None)
    } else {
        (&item.title, item.blocked_reason.as_deref())
    }
}

fn plan_summary(plan: &TodoPlanPages, needs_restart: bool) -> (String, bool) {
    if plan.next_cursor.is_some() {
        return (
            format!(
                "Showing {} of {} saved steps",
                plan.items.len(),
                plan.total_items
            ),
            false,
        );
    }
    let completed = plan
        .items
        .iter()
        .filter(|item| item.status == TodoStatus::Completed)
        .count();
    let mut summary = format!("{completed} of {} done", plan.total_items);
    let Some(item) = selected_plan_step(&plan.items) else {
        return (summary, false);
    };
    let restart_block_selected = needs_restart
        && item.blocked_reason.as_deref().is_some_and(|reason| {
            reason.eq_ignore_ascii_case("The seat has not checked in")
                || reason.eq_ignore_ascii_case("Waiting for the seat to become available")
        });
    if is_seat_recovery_wait(item, needs_restart) || restart_block_selected {
        summary.push_str(" · ");
        summary.push_str(SEAT_RECOVERY_SUMMARY);
        return (summary, true);
    }
    if item.blocked_reason.as_deref().is_some_and(|reason| {
        reason.eq_ignore_ascii_case("The seat has not checked in")
            && item.title == SEAT_RECOVERY_STEP_TITLE
    }) {
        summary.push_str(" · Blocked: ");
    } else {
        summary.push_str(" · ");
    }
    summary.push_str(&item.title);
    (summary, false)
}

fn selected_plan_step(items: &[TodoItem]) -> Option<&TodoItem> {
    items
        .iter()
        .find(|item| item.blocked_reason.is_some())
        .or_else(|| {
            items
                .iter()
                .find(|item| item.status == TodoStatus::InProgress)
        })
        .or_else(|| items.iter().find(|item| item.status == TodoStatus::Pending))
}

fn todo_item_row(item: &TodoItem, needs_restart: bool, cx: &gpui::App) -> impl IntoElement + use<> {
    let theme = cx.hull_theme();
    let recovery_wait = is_seat_recovery_wait(item, needs_restart);
    let (title, reason) = plan_item_copy(item, needs_restart);
    let status_icon = if item.blocked_reason.is_some() {
        Icon::new(IconName::TriangleAlert)
            .size(px(ICON_SIZE_SM))
            .text_color(theme.status_waiting)
            .into_any_element()
    } else {
        match item.status {
            TodoStatus::Pending => Icon::new(IconName::Circle)
                .size(px(ICON_SIZE_SM))
                .text_color(theme.text_muted)
                .into_any_element(),
            TodoStatus::InProgress => div()
                .size(px(ICON_SIZE_SM))
                .rounded_full()
                .bg(theme.status_running)
                .into_any_element(),
            TodoStatus::Completed => Icon::new(IconName::CircleCheck)
                .size(px(ICON_SIZE_SM))
                .text_color(theme.text_muted)
                .into_any_element(),
            TodoStatus::Cancelled => Icon::new(IconName::CircleX)
                .size(px(ICON_SIZE_SM))
                .text_color(theme.text_faint)
                .into_any_element(),
        }
    };
    let status_label = if item.blocked_reason.is_some() {
        "Waiting"
    } else {
        match item.status {
            TodoStatus::Pending => "Next",
            TodoStatus::InProgress => "Working",
            TodoStatus::Completed => "Done",
            TodoStatus::Cancelled => "Cancelled",
        }
    };
    let title_color = if recovery_wait {
        theme.status_waiting
    } else if item.status == TodoStatus::Completed {
        theme.text_muted
    } else {
        theme.text
    };
    let mut details = div().flex_1().min_w_0().flex().flex_col().child(
        div()
            .id(format!("seat-plan-item-title-{}", item.id))
            .w_full()
            .h(px(TODO_PLAN_ITEM_ROW_HEIGHT))
            .flex()
            .items_center()
            .text_size(px(BODY_SIZE))
            .text_color(title_color)
            .truncate()
            .child(title.to_owned())
            .test_support(),
    );
    details = details.child(
        div()
            .id(format!("seat-plan-item-status-{}", item.id))
            .w_full()
            .text_size(px(META_SIZE))
            .text_color(if item.status == TodoStatus::InProgress {
                theme.status_running
            } else if item.blocked_reason.is_some() {
                theme.status_waiting
            } else {
                theme.text_muted
            })
            .child(status_label)
            .test_support(),
    );
    if let Some(reason) = reason {
        details = details.child(
            div()
                .w_full()
                .text_size(px(META_SIZE))
                .text_color(theme.status_waiting)
                .whitespace_normal()
                .child(reason.to_owned()),
        );
    }
    div()
        .w_full()
        .flex()
        .items_start()
        .gap(px(spacing::XS))
        .id(format!("seat-plan-item-{}", item.id))
        .child(status_icon)
        .child(details)
}

#[cfg(test)]
mod tests;
