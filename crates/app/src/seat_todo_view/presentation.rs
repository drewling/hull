use super::{SeatTodoView, todo_item_row};
use crate::theme::spacing;
use gpui::{
    Context, InteractiveElement, IntoElement, ParentElement, StatefulInteractiveElement, Styled,
    div, prelude::*, px,
};
use gpui_component::scroll::ScrollableElement;
use hull_core::TodoPlanPage;

pub(super) fn render_expanded_plan(
    view: &SeatTodoView,
    plan: &TodoPlanPage,
    cx: &mut Context<SeatTodoView>,
) -> impl IntoElement {
    div()
        .w_full()
        .min_h_0()
        .when(view.fallback_scroll.1.get(), |content| content.flex_none())
        .max_w(px(crate::components::CHAT_COLUMN_MAX_WIDTH))
        .mx_auto()
        .flex()
        .flex_col()
        .child(render_ready_plan(view, plan, cx))
}

fn render_ready_plan(
    view: &SeatTodoView,
    plan: &TodoPlanPage,
    cx: &mut Context<SeatTodoView>,
) -> gpui::AnyElement {
    div()
        .id("seat-todo-plan-scroll")
        .debug_selector(|| "seat-todo-plan-scroll".into())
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
        .child(render_plan(
            &plan.items,
            super::seat_needs_restart(view.attention),
            cx,
        ))
        .when(!view.fallback_scroll.1.get(), |list| {
            list.vertical_scrollbar(&view.plan_scroll)
        })
        .into_any_element()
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
