//! Compact presentation of the persisted plan shared by a seat and its project lead.

mod paging;
mod presentation;

use crate::theme::ActiveHullTheme as _;
use gpui::{
    Context, DismissEvent, EventEmitter, FocusHandle, InteractiveElement, Render, ScrollHandle,
    StatefulInteractiveElement, Task, Window, div, prelude::*, px,
};
use gpui_component::{ElementExt as _, Icon, h_flex, v_flex};
use gpui_kit::{TestSupportExt, assets::IconName};
use hull_core::{AttentionReason, SeatAttention, TodoItem, TodoStatus};

use crate::{
    runtime_data::{RuntimeHostData, RuntimeProjectData},
    seat_view::SeatViewTarget,
    theme::{BODY_SIZE, ICON_SIZE_SM, INLINE_ICON_SIZE, LABEL_SIZE, META_SIZE, spacing},
};
use paging::{TodoPlanLoadState, TodoPlanPages};
use std::rc::Rc;

const TODO_PLAN_ITEM_ROW_HEIGHT: f32 = 19.0;
const WORK_PLAN_HEADER_HEIGHT: f32 = 48.0;
const WORK_PLAN_HEADER_TOP: f32 = 10.0;
const WORK_PLAN_SINGLE_LINE_TITLE_TOP: f32 = 16.0;
const WORK_PLAN_TEXT_LINE_HEIGHT: f32 = 16.0;
const WORK_PLAN_COUNT_LINE_HEIGHT: f32 = 15.0;
const WORK_PLAN_STATUS_LINE_HEIGHT: f32 = 13.0;
const WORK_PLAN_TITLE_BOTTOM: f32 = 3.0;
const TODO_PLAN_ITEM_HEIGHT: f32 = 40.0;
const TODO_PLAN_ICON_COLUMN_WIDTH: f32 = 14.0;
const TODO_PLAN_ICON_GAP: f32 = 10.0;
const TODO_PLAN_SCROLL_MAX_HEIGHT: f32 = 300.0;
const WORK_PLAN_POPOVER_WIDTH: f32 = 272.0;
const WORK_PLAN_PANEL_RADIUS: f32 = 12.0;
const WORK_PLAN_LOADING_BODY_MIN_HEIGHT: f32 = 64.0;
const WORK_PLAN_LOADING_BODY_TOP: f32 = 18.0;
const WORK_PLAN_ERROR_HEIGHT: f32 = 88.0;
const WORK_PLAN_RETRY_WIDTH: f32 = 144.0;
const WORK_PLAN_RETRY_HEIGHT: f32 = 28.0;
const SEAT_RECOVERY_STEP_TITLE: &str = "Resume work after seat recovery";
const SEAT_RECOVERY_WAIT: &str = "Waiting for the seat to become available";

pub(crate) struct SeatTodoView {
    data: RuntimeHostData,
    target: SeatViewTarget,
    state: TodoPlanLoadState,
    expanded: bool,
    plan_scroll: ScrollHandle,
    pub(crate) fallback_scroll: (ScrollHandle, std::rc::Rc<std::cell::Cell<bool>>),
    close_focus: FocusHandle,
    close_was_focused: std::rc::Rc<std::cell::Cell<bool>>,
    retry_focus: FocusHandle,
    retry_was_focused: std::rc::Rc<std::cell::Cell<bool>>,
    was_fallback: bool,
    viewport: gpui::Size<gpui::Pixels>,
    plan_scroll_focus: FocusHandle,
    continuation_focus: FocusHandle,
    continuation_was_focused: std::rc::Rc<std::cell::Cell<bool>>,
    was_continuation_error: bool,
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
            fallback_scroll: Default::default(),
            close_focus: cx.focus_handle(),
            close_was_focused: Default::default(),
            retry_focus: cx.focus_handle(),
            retry_was_focused: Default::default(),
            was_fallback: false,
            viewport: window.viewport_size(),
            plan_scroll_focus: cx.focus_handle().tab_stop(true),
            continuation_focus: cx.focus_handle(),
            continuation_was_focused: std::rc::Rc::default(),
            was_continuation_error: false,
            load_task: None,
            attention,
        };
        view.load(window, cx);
        view
    }

    pub(crate) fn minimum_chrome_height(&self) -> f32 {
        WORK_PLAN_HEADER_HEIGHT
            + if matches!(self.state, TodoPlanLoadState::Failed(_)) {
                WORK_PLAN_ERROR_HEIGHT
            } else {
                WORK_PLAN_LOADING_BODY_MIN_HEIGHT
            }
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
            .relative()
            .w_full()
            .items_start()
            .justify_between()
            .h(px(WORK_PLAN_HEADER_HEIGHT))
            .flex_shrink_0()
            .px(px(spacing::MD))
            .pt(px(WORK_PLAN_HEADER_TOP))
            .child(
                div()
                    .absolute()
                    .top(px(WORK_PLAN_HEADER_HEIGHT))
                    .left_0()
                    .right_0()
                    .h(px(1.))
                    .bg(cx.hull_theme().border),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .when(
                        matches!(
                            self.state,
                            TodoPlanLoadState::Loading | TodoPlanLoadState::Failed(_)
                        ),
                        |title| {
                            title.pt(px(WORK_PLAN_SINGLE_LINE_TITLE_TOP - WORK_PLAN_HEADER_TOP))
                        },
                    )
                    .child(
                        div()
                            .id("seat-work-plan-heading")
                            .text_size(px(BODY_SIZE))
                            .line_height(px(WORK_PLAN_TEXT_LINE_HEIGHT))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(cx.hull_theme().text)
                            .child("Work plan")
                            .test_support(),
                    )
                    .when_some(
                        match &self.state {
                            TodoPlanLoadState::Ready(plan) if !plan.items.is_empty() => {
                                Some(plan_summary(plan))
                            }
                            _ => None,
                        },
                        |header, summary| {
                            header.child(
                                div()
                                    .text_size(px(META_SIZE))
                                    .line_height(px(WORK_PLAN_COUNT_LINE_HEIGHT))
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .text_color(cx.hull_theme().text_muted)
                                    .child(summary),
                            )
                        },
                    ),
            )
            .child(
                div()
                    .id("work-plan-close-region")
                    .track_focus(&self.close_focus)
                    .when(self.fallback_scroll.1.get(), |header| {
                        header.on_prepaint(crate::components::reveal_focused(
                            self.fallback_scroll.0.clone(),
                            self.close_focus.clone(),
                            self.close_was_focused.clone(),
                        ))
                    })
                    .child(
                        crate::components::action_button(
                            "close-seat-work-plan",
                            crate::components::ActionVariant::IconSquare,
                            crate::components::ActionSize::Default,
                        )
                        .accessibility_label("Close work plan")
                        .tooltip("Close work plan")
                        .mr(px(-spacing::XS))
                        .mt(px(-spacing::XXXS))
                        .text_color(cx.hull_theme().text_muted)
                        .icon(IconName::X)
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(DismissEvent))),
                    ),
            )
    }

    fn render_plan_error(&self, failure: Rc<()>, cx: &mut Context<Self>) -> impl IntoElement {
        let message = "Couldn’t load the work plan.";
        let target = self.target;
        v_flex()
            .w_full()
            .h(px(WORK_PLAN_ERROR_HEIGHT))
            .flex_shrink_0()
            .items_start()
            .gap(px(spacing::XS))
            .px(px(spacing::MD))
            .pt(px(spacing::MD))
            .child(
                div()
                    .id("seat-work-plan-error")
                    .text_size(px(BODY_SIZE))
                    .line_height(px(WORK_PLAN_TEXT_LINE_HEIGHT))
                    .font_weight(gpui::FontWeight::NORMAL)
                    .text_color(cx.hull_theme().text)
                    .role(gpui::Role::Status)
                    .child(message)
                    .test_support(),
            )
            .child(
                div()
                    .id("work-plan-retry-region")
                    .track_focus(&self.retry_focus)
                    .when(self.fallback_scroll.1.get(), |region| {
                        region.on_prepaint(crate::components::reveal_focused(
                            self.fallback_scroll.0.clone(),
                            self.retry_focus.clone(),
                            self.retry_was_focused.clone(),
                        ))
                    })
                    .child(
                        crate::components::action_button(
                            "refresh-seat-todo-plan",
                            crate::components::ActionVariant::Primary,
                            crate::components::ActionSize::Default,
                        )
                        .label("Retry")
                        .w(px(WORK_PLAN_RETRY_WIDTH))
                        .h(px(WORK_PLAN_RETRY_HEIGHT))
                        .accessibility_label("Retry loading the work plan")
                        .on_click(cx.listener(
                            move |this, _, window, cx| {
                                if this.target != target
                                    || !matches!(&this.state, TodoPlanLoadState::Failed(live) if Rc::ptr_eq(live, &failure))
                                {
                                    return;
                                }
                                if window.last_input_was_keyboard()
                                    && this.retry_focus.contains_focused(window, cx)
                                {
                                    // Close precedes Retry in the error panel's tab order.
                                    window.focus_prev(cx);
                                }
                                this.load(window, cx);
                            },
                        )),
                    ),
            )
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
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let fallback = self.fallback_scroll.1.get();
        let viewport = window.viewport_size();
        if fallback != self.was_fallback || viewport != self.viewport {
            self.close_was_focused.set(false);
            self.retry_was_focused.set(false);
            self.continuation_was_focused.set(false);
            self.was_fallback = fallback;
            self.viewport = viewport;
        }
        let continuation_error = matches!(&self.state, TodoPlanLoadState::Ready(plan) if plan.continuation_error.is_some());
        if continuation_error != self.was_continuation_error {
            self.continuation_was_focused.set(false);
            self.was_continuation_error = continuation_error;
        }
        let theme = cx.hull_theme();
        let mut panel = div()
            .id("seat-work-plan-panel")
            .debug_selector(|| "seat-work-plan-panel".into())
            .w(px(WORK_PLAN_POPOVER_WIDTH))
            .max_w_full()
            .min_h_0()
            .map(|panel| crate::components::popup_fallback_scroll(panel, &self.fallback_scroll))
            .flex()
            .flex_col()
            .rounded(px(WORK_PLAN_PANEL_RADIUS))
            // Keep the stroke inside the measured header and body bounds.
            .shadow(vec![
                gpui::BoxShadow::new(px(0.), px(0.), theme.border.into())
                    .spread_radius(px(1.))
                    .inset(),
            ])
            .bg(theme.raised)
            .text_color(theme.text)
            .child(self.render_popover_header(cx));
        panel = match &self.state {
            TodoPlanLoadState::Loading => panel.child(
                h_flex()
                    .id("work-plan-loading")
                    .role(gpui::Role::Status)
                    .aria_label("Loading work plan…")
                    .w_full()
                    .min_h(px(WORK_PLAN_LOADING_BODY_MIN_HEIGHT))
                    .items_start()
                    .gap(px(spacing::XS))
                    .px(px(spacing::MD))
                    .pt(px(WORK_PLAN_LOADING_BODY_TOP))
                    .child(crate::hull_spinner::hull_spinner(
                        crate::hull_spinner::HULL_SPINNER_INLINE_SIZE,
                        true,
                        cx,
                    ))
                    .text_size(px(BODY_SIZE))
                    .text_color(theme.text_muted)
                    .line_height(px(WORK_PLAN_TEXT_LINE_HEIGHT))
                    .child("Loading work plan…"),
            ),
            TodoPlanLoadState::Failed(failure) => {
                panel.child(self.render_plan_error(failure.clone(), cx))
            }
            TodoPlanLoadState::Ready(plan) if plan.items.is_empty() => panel,
            TodoPlanLoadState::Ready(plan) => {
                panel.child(presentation::render_expanded_plan(self, plan, cx))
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
    let title = item.title.strip_prefix("Blocked: ").unwrap_or(&item.title);
    if is_seat_recovery_wait(item, needs_restart) {
        (title, Some(SEAT_RECOVERY_WAIT))
    } else {
        (title, item.blocked_reason.as_deref())
    }
}

fn plan_summary(plan: &TodoPlanPages) -> String {
    if plan.next_cursor.is_some() {
        return format!(
            "Showing {} of {} saved steps",
            plan.items.len(),
            plan.total_items
        );
    }
    let completed = plan
        .items
        .iter()
        .filter(|item| item.status == TodoStatus::Completed)
        .count();
    format!("{completed} of {} done", plan.total_items)
}

fn todo_item_row(item: &TodoItem, needs_restart: bool, cx: &gpui::App) -> impl IntoElement + use<> {
    let theme = cx.hull_theme();
    let (title, reason) = plan_item_copy(item, needs_restart);
    let status_icon = if item.blocked_reason.is_some() {
        Icon::new(IconName::TriangleAlert)
            .size(px(INLINE_ICON_SIZE))
            .text_color(theme.status_waiting)
            .into_any_element()
    } else {
        match item.status {
            TodoStatus::Pending => div()
                .size(px(ICON_SIZE_SM))
                .m(px(spacing::XXXS / 2.))
                .rounded_full()
                .border_1()
                .border_color(theme.text_muted)
                .into_any_element(),
            TodoStatus::InProgress => div()
                .size(px(ICON_SIZE_SM))
                .m(px(spacing::XXXS / 2.))
                .rounded_full()
                .bg(theme.status_running)
                .into_any_element(),
            TodoStatus::Completed => Icon::new(IconName::CircleCheck)
                .size(px(INLINE_ICON_SIZE))
                .text_color(theme.text_muted)
                .into_any_element(),
            TodoStatus::Cancelled => Icon::new(IconName::CircleX)
                .size(px(INLINE_ICON_SIZE))
                .text_color(theme.text_faint)
                .into_any_element(),
        }
    };
    let status_label = if item.blocked_reason.is_some() {
        reason.unwrap_or("Waiting")
    } else {
        match item.status {
            TodoStatus::Pending => "Next",
            TodoStatus::InProgress => "Working",
            TodoStatus::Completed => "Done",
            TodoStatus::Cancelled => "Cancelled",
        }
    };
    let mut details = div()
        .flex_1()
        .min_w_0()
        .pb(px(spacing::XS))
        .flex()
        .flex_col()
        .child(
            div()
                .id(format!("seat-plan-item-title-{}", item.id))
                .w_full()
                .min_h(px(TODO_PLAN_ITEM_ROW_HEIGHT))
                .pb(px(WORK_PLAN_TITLE_BOTTOM))
                .text_size(px(BODY_SIZE))
                .line_height(px(WORK_PLAN_TEXT_LINE_HEIGHT))
                .font_weight(
                    if item.status == TodoStatus::InProgress && item.blocked_reason.is_none() {
                        gpui::FontWeight::MEDIUM
                    } else {
                        gpui::FontWeight::NORMAL
                    },
                )
                .text_color(theme.text)
                .whitespace_normal()
                .child(title.to_owned())
                .test_support(),
        );
    details = details.child(
        div()
            .id(format!("seat-plan-item-status-{}", item.id))
            .w_full()
            .text_size(px(LABEL_SIZE))
            .line_height(px(WORK_PLAN_STATUS_LINE_HEIGHT))
            .text_color(if item.blocked_reason.is_some() {
                theme.status_waiting
            } else {
                theme.text_muted
            })
            .child(status_label.to_owned())
            .test_support(),
    );
    div()
        .w_full()
        .min_h(px(TODO_PLAN_ITEM_HEIGHT))
        .flex()
        .items_start()
        .px(px(spacing::MD))
        .gap(px(TODO_PLAN_ICON_GAP))
        .id(format!("seat-plan-item-{}", item.id))
        .child(
            div()
                .w(px(TODO_PLAN_ICON_COLUMN_WIDTH))
                .pt(px(if item.blocked_reason.is_some() {
                    spacing::XXXS / 2.
                } else {
                    spacing::XXXS
                }))
                .child(status_icon),
        )
        .child(details)
}

#[cfg(test)]
mod tests;
