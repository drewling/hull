//! Compact presentation of the persisted plan shared by a seat and its project lead.

mod paging;
mod presentation;

use crate::theme::ActiveHullTheme as _;
use gpui::{Context, Render, ScrollHandle, Task, Window, div, prelude::*, px};
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::{Icon, Sizable, h_flex};
use gpui_kit::assets::IconName;
use hull_core::{AttentionReason, SeatAttention, TodoItem, TodoStatus};

use crate::components::CHAT_COLUMN_MAX_WIDTH;
use crate::{
    runtime_data::{RuntimeHostData, RuntimeProjectData},
    seat_view::SeatViewTarget,
    theme::{BODY_SIZE, CONTROL_RADIUS, ICON_SIZE_SM, META_SIZE, spacing},
};
use paging::{TodoPlanLoadState, TodoPlanPages};

const TODO_PLAN_ITEM_ROW_HEIGHT: f32 = 28.0;
const TODO_PLAN_SCROLL_MAX_HEIGHT: f32 = 300.0;
const SEAT_RECOVERY_STEP_TITLE: &str = "Resume work after seat recovery";
const SEAT_RECOVERY_SUMMARY: &str = "Waiting: this seat needs to be restarted";

pub(crate) struct SeatTodoView {
    data: RuntimeHostData,
    target: SeatViewTarget,
    state: TodoPlanLoadState,
    expanded: bool,
    has_completed_initial_load: bool,
    initial_expansion_override: Option<bool>,
    plan_scroll: ScrollHandle,
    load_task: Option<Task<()>>,
    attention: SeatAttention,
}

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
            has_completed_initial_load: false,
            initial_expansion_override: None,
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
        self.has_completed_initial_load = false;
        self.initial_expansion_override = None;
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

    fn render_header(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let (summary, error, waiting) = match &self.state {
            TodoPlanLoadState::Loading => ("Loading saved steps…".to_owned(), false, false),
            TodoPlanLoadState::Failed(_) => (String::new(), true, false),
            TodoPlanLoadState::Changed => (
                "The saved plan changed. Refresh to load the current steps.".to_owned(),
                true,
                false,
            ),
            TodoPlanLoadState::Ready(plan) if plan.continuation_error => {
                ("Couldn't load more saved steps".to_owned(), true, false)
            }
            TodoPlanLoadState::Ready(plan) => {
                let (summary, waiting) = plan_summary(plan, seat_needs_restart(self.attention));
                (summary, false, waiting)
            }
        };
        let summary_color = if error {
            cx.hull_theme().status_error
        } else if waiting {
            cx.hull_theme().status_waiting
        } else {
            cx.hull_theme().text_muted
        };
        let refresh = matches!(
            &self.state,
            TodoPlanLoadState::Failed(_) | TodoPlanLoadState::Changed
        )
        .then(|| self.render_plan_refresh(cx));
        h_flex()
            .w_full()
            .pt(px(spacing::XS))
            .min_w_0()
            .items_center()
            .gap(px(spacing::SM))
            .child(self.render_plan_toggle(summary, summary_color, cx))
            .children(refresh)
    }

    fn render_plan_toggle(
        &mut self,
        summary: String,
        summary_color: gpui::Rgba,
        cx: &mut Context<Self>,
    ) -> Button {
        let expanded = self.expanded;
        let theme = cx.hull_theme();
        Button::new("toggle-seat-todo-plan")
            .flex_1()
            .min_w_0()
            .rounded(px(CONTROL_RADIUS))
            .border_1()
            .border_color(theme.border)
            .focus_visible(|style| style.border_color(theme.focus))
            .ghost()
            .small()
            .w_full()
            .accessibility_label(if expanded {
                "Collapse work plan"
            } else {
                "Expand work plan"
            })
            .on_click(cx.listener(|this, _, window, cx| {
                this.expanded = !this.expanded;
                if !this.has_completed_initial_load {
                    this.initial_expansion_override = Some(this.expanded);
                }
                this.schedule_plan_measurement(window, cx);
                cx.notify();
            }))
            .child(
                h_flex()
                    .w_full()
                    .min_w_0()
                    .overflow_hidden()
                    .items_center()
                    .justify_between()
                    .gap(px(spacing::SM))
                    .child(
                        div()
                            .flex_none()
                            .text_size(px(BODY_SIZE))
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .child("Work plan"),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_1()
                            .min_w_0()
                            .items_center()
                            .gap(px(spacing::XS))
                            .text_ellipsis()
                            .text_size(px(META_SIZE))
                            .text_color(summary_color)
                            .children(matches!(self.state, TodoPlanLoadState::Loading).then(|| {
                                crate::hull_spinner::hull_spinner(
                                    crate::hull_spinner::HULL_SPINNER_INLINE_SIZE,
                                    true,
                                    cx,
                                )
                            }))
                            .child(summary),
                    )
                    .child(
                        Icon::new(if expanded {
                            IconName::ChevronUp
                        } else {
                            IconName::ChevronDown
                        })
                        .xsmall()
                        .flex_none()
                        .text_color(theme.text_muted),
                    ),
            )
    }

    fn render_plan_refresh(&mut self, cx: &mut Context<Self>) -> Button {
        let theme = cx.hull_theme();
        let label = if matches!(&self.state, TodoPlanLoadState::Changed) {
            "Refresh changed saved plan"
        } else if matches!(&self.state, TodoPlanLoadState::Failed(_)) {
            "Retry loading saved steps"
        } else {
            "Refresh"
        };
        Button::new("refresh-seat-todo-plan")
            .rounded(px(CONTROL_RADIUS))
            .border_1()
            .border_color(gpui::rgba(0x0000_0000))
            .focus_visible(|style| style.border_color(theme.focus))
            .icon(IconName::RefreshCw)
            .small()
            .ghost()
            .flex_shrink_0()
            .accessibility_label(label)
            .tooltip(label)
            .on_click(cx.listener(|this, _, window, cx| this.load(window, cx)))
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
        if matches!(&self.state, TodoPlanLoadState::Ready(plan) if plan.items.is_empty()) {
            return div();
        }
        let mut panel = div().w_full().flex().flex_col();
        panel = panel.child(self.render_header(cx));
        if self.expanded {
            panel = panel.child(self.render_expanded_plan(cx));
        }
        div()
            .w_full()
            .flex()
            .justify_center()
            // px(MD) keeps the bar on the same inset as the header and messages when the
            // column fills a narrow window.
            .child(
                div()
                    .w_full()
                    .max_w(px(CHAT_COLUMN_MAX_WIDTH))
                    .px(px(spacing::MD))
                    .child(panel),
            )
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
    let (icon, color) = if item.blocked_reason.is_some() {
        (IconName::TriangleAlert, theme.status_waiting)
    } else {
        match item.status {
            TodoStatus::Pending => (IconName::Circle, theme.text_muted),
            TodoStatus::InProgress => (IconName::LoaderCircle, theme.accent),
            TodoStatus::Completed => (IconName::CircleCheck, theme.text_muted),
            TodoStatus::Cancelled => (IconName::CircleX, theme.text_faint),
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
            .w_full()
            .h(px(TODO_PLAN_ITEM_ROW_HEIGHT))
            .flex()
            .items_center()
            .text_size(px(BODY_SIZE))
            .text_color(title_color)
            .truncate()
            .child(title.to_owned()),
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
        .child(
            Icon::new(icon)
                .size(px(ICON_SIZE_SM))
                .flex_none()
                .text_color(color),
        )
        .child(details)
}

#[cfg(test)]
mod tests;
