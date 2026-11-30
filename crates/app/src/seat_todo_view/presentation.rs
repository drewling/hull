use super::{SeatTodoView, TodoPlanLoadState, TodoPlanPages, todo_item_row};
use crate::theme::{ActiveHullTheme as _, META_SIZE, spacing};
use gpui::{
    Context, InteractiveElement, IntoElement, MouseButton, ParentElement,
    StatefulInteractiveElement, Styled, div, prelude::*, px,
};
use gpui_component::ElementExt as _;
use gpui_component::scroll::ScrollableElement;
use std::rc::Rc;

pub(super) fn render_expanded_plan(
    view: &SeatTodoView,
    plan: &TodoPlanPages,
    cx: &mut Context<SeatTodoView>,
) -> impl IntoElement {
    let scroll = if view.fallback_scroll.1.get() {
        &view.fallback_scroll.0
    } else {
        &view.plan_scroll
    };
    let max_scroll = scroll.max_offset().y;
    let has_more_steps = max_scroll > px(0.) && scroll.offset().y > -max_scroll;
    div()
        .w_full()
        .min_h_0()
        .when(view.fallback_scroll.1.get(), |content| content.flex_none())
        .max_w(px(crate::components::CHAT_COLUMN_MAX_WIDTH))
        .mx_auto()
        .flex()
        .flex_col()
        .child(render_ready_plan(view, plan, scroll, cx))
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
    scroll: &gpui::ScrollHandle,
    cx: &mut Context<SeatTodoView>,
) -> gpui::AnyElement {
    let continuation = render_plan_continuation(view, plan, cx).map(|control| {
        div()
            .p(px(crate::components::FOCUS_REVEAL_INSET))
            .track_focus(&view.continuation_focus)
            .on_prepaint(crate::components::reveal_focused(
                scroll.clone(),
                view.continuation_focus.clone(),
                view.continuation_was_focused.clone(),
            ))
            .tab_stop(false)
            .child(control)
    });
    div()
        .id("seat-todo-plan-scroll")
        .relative()
        .flex()
        .flex_col()
        .min_h_0()
        .when(!view.fallback_scroll.1.get(), |list| {
            list.max_h(px(super::TODO_PLAN_SCROLL_MAX_HEIGHT))
                .track_scroll(&view.plan_scroll)
                .overflow_y_scroll()
        })
        .when(view.fallback_scroll.1.get(), |list| list.flex_none())
        .track_focus(&view.plan_scroll_focus)
        .tab_stop(true)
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
        .when(!view.fallback_scroll.1.get(), |list| {
            list.vertical_scrollbar(&view.plan_scroll)
        })
        .into_any_element()
}

fn render_plan_continuation(
    view: &SeatTodoView,
    plan: &TodoPlanPages,
    cx: &mut Context<SeatTodoView>,
) -> Option<gpui::AnyElement> {
    let cursor = plan.next_cursor.clone()?;
    let target = view.target;
    let failure = plan.continuation_error.clone();
    let action = crate::components::action_button(
        "seat-todo-plan-continuation",
        crate::components::ActionVariant::Ghost,
        crate::components::ActionSize::Small,
    )
    .on_click(cx.listener(move |this, _, window, cx| {
        if this.target != target
            || !matches!(
                &this.state,
                TodoPlanLoadState::Ready(current)
                    if current.next_cursor.as_ref() == Some(&cursor)
                        && match (&current.continuation_error, &failure) {
                            (None, None) => true,
                            (Some(current), Some(failure)) => Rc::ptr_eq(current, failure),
                            _ => false,
                        }
                        && !current.loading_more
            )
        {
            return;
        }
        this.load_more(window, cx);
    }));
    if plan.continuation_error.is_some() {
        let message = "Couldn't load more steps. Loaded steps are still shown.";
        let theme = cx.hull_theme();
        return Some(
            crate::components::error_row(
                div()
                    .id("seat-todo-plan-continuation-error")
                    .text_size(px(META_SIZE))
                    .text_color(theme.status_error)
                    .role(gpui::Role::Status)
                    .aria_label(message)
                    .child(message),
                action
                    .label("Retry")
                    .accessibility_label("Retry loading more saved steps"),
            )
            .w_full()
            .justify_between()
            .into_any_element(),
        );
    }
    Some(
        action
            .label(if plan.loading_more {
                "Loading more saved steps…".to_owned()
            } else {
                format!(
                    "Load more steps ({} of {})",
                    plan.items.len(),
                    plan.total_items
                )
            })
            .accessibility_label(if plan.loading_more {
                "Loading more saved steps…"
            } else {
                "Load more saved steps"
            })
            .when(plan.loading_more, |action| action.role(gpui::Role::Status))
            .into_any_element(),
    )
}

fn render_plan(
    items: &[hull_core::TodoItem],
    needs_restart: bool,
    cx: &gpui::App,
) -> impl IntoElement + use<> {
    let mut content = div()
        .flex_none()
        .w_full()
        .pt(px(spacing::MD))
        .pb(px(spacing::SM))
        .flex()
        .flex_col()
        .gap(px(spacing::XXS));
    for item in items {
        content = content.child(todo_item_row(item, needs_restart, cx));
    }
    content
}
