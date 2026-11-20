use super::{SeatTodoView, TodoPlanLoadState, TodoPlanPages, todo_item_row};
use crate::runtime_data::ProjectLoadError;
use crate::theme::{ActiveHullTheme as _, META_SIZE, spacing};
use gpui::{
    Context, InteractiveElement, IntoElement, MouseButton, ParentElement,
    StatefulInteractiveElement, Styled, div, prelude::*, px,
};
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::scroll::ScrollableElement;
use gpui_component::{Sizable, h_flex};
use gpui_kit::TestSupportExt;
use hull_runtime::RuntimeStoreErrorKind;

pub(super) fn render_expanded_plan(
    view: &SeatTodoView,
    cx: &mut Context<SeatTodoView>,
) -> impl IntoElement {
    let max_scroll = view.plan_scroll.max_offset().y;
    let has_more_steps = max_scroll > px(0.) && view.plan_scroll.offset().y > -max_scroll;
    let body = match &view.state {
        TodoPlanLoadState::Loading => div()
            .py(px(spacing::XS))
            .text_size(px(META_SIZE))
            .text_color(cx.hull_theme().text_muted)
            .child("Reading the saved plan")
            .into_any_element(),
        TodoPlanLoadState::Changed => render_changed_plan(cx),
        TodoPlanLoadState::Failed(error) => render_failed_plan(error, cx),
        TodoPlanLoadState::Ready(plan) => render_ready_plan(view, plan, cx),
    };
    div()
        .w_full()
        .max_w(px(crate::components::CHAT_COLUMN_MAX_WIDTH))
        .mx_auto()
        .flex()
        .flex_col()
        .child(body)
        .when(has_more_steps, |content| {
            content.child(
                div()
                    .pt(px(spacing::XS))
                    .text_size(px(META_SIZE))
                    .text_color(cx.hull_theme().text_muted)
                    .child("More steps below"),
            )
        })
}

fn render_ready_plan(
    view: &SeatTodoView,
    plan: &TodoPlanPages,
    cx: &mut Context<SeatTodoView>,
) -> gpui::AnyElement {
    let continuation = render_plan_continuation(plan, cx);
    div()
        .id("seat-todo-plan-scroll")
        .max_h(px(super::TODO_PLAN_SCROLL_MAX_HEIGHT))
        .track_scroll(&view.plan_scroll)
        .focusable()
        .tab_stop(true)
        .overflow_y_scrollbar()
        .on_scroll_wheel(cx.listener(|_this, _, window, cx| {
            cx.on_next_frame(window, |_, _, cx| cx.notify());
        }))
        .on_key_down(
            cx.listener(|_this, event: &gpui::KeyDownEvent, window, cx| {
                if matches!(
                    event.keystroke.key.as_str(),
                    "up" | "down" | "pageup" | "pagedown" | "home" | "end" | "space"
                ) {
                    cx.on_next_frame(window, |_, _, cx| cx.notify());
                }
            }),
        )
        .on_mouse_move(
            cx.listener(|_this, event: &gpui::MouseMoveEvent, window, cx| {
                if event.dragging() {
                    cx.on_next_frame(window, |_, _, cx| cx.notify());
                }
            }),
        )
        .on_mouse_up(
            MouseButton::Left,
            cx.listener(|_this, _, window, cx| {
                cx.on_next_frame(window, |_, _, cx| cx.notify());
            }),
        )
        .child(render_plan(
            &plan.items,
            super::seat_needs_restart(view.attention),
            cx,
        ))
        .children(continuation)
        .into_any_element()
}

fn render_changed_plan(cx: &mut Context<SeatTodoView>) -> gpui::AnyElement {
    let message = "The saved plan changed. Refresh to load the current steps.";
    div()
        .id("seat-plan-load-changed")
        .text_size(px(META_SIZE))
        .text_color(cx.hull_theme().status_error)
        .role(gpui::Role::Status)
        .aria_label(message)
        .child(message)
        .into_any_element()
}

fn render_failed_plan(
    error: &ProjectLoadError,
    cx: &mut Context<SeatTodoView>,
) -> gpui::AnyElement {
    let message = match error {
        ProjectLoadError::Busy => "Hull is busy. Try again shortly.",
        ProjectLoadError::Runtime(error)
            if error.store_error_kind() == Some(RuntimeStoreErrorKind::TodoPlanTooLarge) =>
        {
            "This saved plan is too large to show. It remains saved."
        }
        ProjectLoadError::Runtime(_) | ProjectLoadError::TaskFailed(_) => {
            "The saved plan could not be read."
        }
        ProjectLoadError::ExecutorStopped => "Hull is stopping. Reopen the project to retry.",
    };
    div()
        .id("seat-plan-load-error")
        .w_full()
        .rounded(px(crate::theme::CONTROL_RADIUS))
        .bg(cx.hull_theme().raised)
        .px(px(spacing::SM))
        .py(px(spacing::XS))
        .text_size(px(META_SIZE))
        .text_color(cx.hull_theme().status_error)
        .role(gpui::Role::Status)
        .aria_label(message)
        .test_support()
        .child(message)
        .into_any_element()
}

fn render_plan_continuation(
    plan: &TodoPlanPages,
    cx: &mut Context<SeatTodoView>,
) -> Option<gpui::AnyElement> {
    let theme = cx.hull_theme();
    if plan.loading_more {
        return Some(
            div()
                .id("seat-todo-plan-loading-more")
                .role(gpui::Role::Status)
                .text_size(px(META_SIZE))
                .text_color(theme.text_muted)
                .child("Loading more saved steps…")
                .into_any_element(),
        );
    }
    if plan.continuation_error {
        return Some(
            h_flex()
                .w_full()
                .items_center()
                .gap(px(spacing::SM))
                .child(
                    div()
                        .id("seat-todo-plan-continuation-error")
                        .flex_1()
                        .text_size(px(META_SIZE))
                        .text_color(theme.status_error)
                        .role(gpui::Role::Status)
                        .child("Couldn't load more steps. Loaded steps are still shown."),
                )
                .child(
                    Button::new("retry-seat-todo-plan-page")
                        .label("Retry")
                        .small()
                        .ghost()
                        .accessibility_label("Retry loading more saved steps")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.load_more(window, cx);
                        })),
                )
                .into_any_element(),
        );
    }
    plan.next_cursor.as_ref()?;
    Some(
        Button::new("load-more-seat-todo-plan")
            .label(format!(
                "Load more steps ({} of {})",
                plan.items.len(),
                plan.total_items
            ))
            .small()
            .ghost()
            .accessibility_label("Load more saved steps")
            .on_click(cx.listener(|this, _, window, cx| {
                this.load_more(window, cx);
            }))
            .into_any_element(),
    )
}

fn render_plan(
    items: &[hull_core::TodoItem],
    needs_restart: bool,
    cx: &gpui::App,
) -> impl IntoElement + use<> {
    let mut content = div().w_full().flex().flex_col().gap(px(spacing::XXS));
    for item in items {
        content = content.child(todo_item_row(item, needs_restart, cx));
    }
    content
}
