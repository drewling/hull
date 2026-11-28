use super::{SeatTodoView, TodoPlanPages, todo_item_row};
use crate::theme::{ActiveHullTheme as _, META_SIZE, spacing};
use gpui::{
    Context, InteractiveElement, IntoElement, MouseButton, ParentElement,
    StatefulInteractiveElement, Styled, div, prelude::*, px,
};
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::scroll::ScrollableElement;
use gpui_component::{Sizable, h_flex};

pub(super) fn render_expanded_plan(
    view: &SeatTodoView,
    plan: &TodoPlanPages,
    cx: &mut Context<SeatTodoView>,
) -> impl IntoElement {
    let max_scroll = view.plan_scroll.max_offset().y;
    let has_more_steps = max_scroll > px(0.) && view.plan_scroll.offset().y > -max_scroll;
    div()
        .w_full()
        .min_h_0()
        .max_w(px(crate::components::CHAT_COLUMN_MAX_WIDTH))
        .mx_auto()
        .flex()
        .flex_col()
        .child(render_ready_plan(view, plan, cx))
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
    let continuation = render_plan_continuation(plan, cx).map(|control| {
        div()
            .track_focus(&view.continuation_focus)
            .tab_stop(false)
            .child(control)
    });
    div()
        .id("seat-todo-plan-scroll")
        .relative()
        .flex()
        .flex_col()
        .min_h_0()
        .max_h(px(super::TODO_PLAN_SCROLL_MAX_HEIGHT))
        .track_scroll(&view.plan_scroll)
        .track_focus(&view.plan_scroll_focus)
        .tab_stop(true)
        .overflow_y_scroll()
        .on_scroll_wheel(cx.listener(|_this, _, window, cx| {
            cx.on_next_frame(window, |_, _, cx| cx.notify());
        }))
        .on_key_down(
            cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                if event.keystroke.key == "tab"
                    && event.keystroke.modifiers == gpui::Modifiers::none()
                    && this.plan_scroll_focus.is_focused(window)
                    && matches!(&this.state, super::TodoPlanLoadState::Ready(plan) if plan.next_cursor.is_some() || plan.continuation_error)
                {
                    this.plan_scroll.scroll_to_bottom();
                    window.prevent_default();
                    cx.stop_propagation();
                    cx.on_next_frame(window, |this, window, cx| {
                        if this.plan_scroll_focus.is_focused(window) {
                            window.focus_next(cx);
                        }
                    });
                    return;
                }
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
        .vertical_scrollbar(&view.plan_scroll)
        .into_any_element()
}

fn render_plan_continuation(
    plan: &TodoPlanPages,
    cx: &mut Context<SeatTodoView>,
) -> Option<gpui::AnyElement> {
    let theme = cx.hull_theme();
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
            .label(if plan.loading_more {
                "Loading more saved steps…".to_owned()
            } else {
                format!(
                    "Load more steps ({} of {})",
                    plan.items.len(),
                    plan.total_items
                )
            })
            .small()
            .ghost()
            .accessibility_label(if plan.loading_more {
                "Loading more saved steps…"
            } else {
                "Load more saved steps"
            })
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
