use super::{SeatTodoView, TodoPlanLoadState, TodoPlanPages, todo_item_row};
use crate::theme::{ActiveHullTheme as _, META_SIZE, spacing};
use gpui::{
    Context, InteractiveElement, IntoElement, ParentElement, StatefulInteractiveElement, Styled,
    div, prelude::*, px,
};
use gpui_component::scroll::ScrollableElement;
use gpui_kit::TestSupportExt as _;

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
    let has_more_steps = steps_below(scroll);
    let measured_scroll = scroll.clone();
    let weak = cx.weak_entity();
    let next_cursor = plan
        .next_cursor
        .clone()
        .filter(|_| !plan.loading_more && plan.continuation_error.is_none());
    let target = view.target;
    div()
        .on_children_prepainted(move |_, window, _| {
            if let Some(cursor) = next_cursor.as_ref()
                && measured_scroll.max_offset().y + measured_scroll.offset().y <= px(64.)
            {
                let weak = weak.clone();
                let cursor = cursor.clone();
                let scroll = measured_scroll.clone();
                window.on_next_frame(move |window, cx| {
                    weak.update(cx, |view, cx| {
                        if view.popup_open
                            && view.expanded
                            && view.target == target
                            && scroll.max_offset().y + scroll.offset().y <= px(64.)
                            && matches!(&view.state, TodoPlanLoadState::Ready(plan)
                                if plan.next_cursor.as_ref() == Some(&cursor)
                                    && !plan.loading_more && plan.continuation_error.is_none())
                        {
                            view.load_more(window, cx);
                        }
                    })
                    .ok();
                });
            }
            // Focus reveal and the fallback viewport can scroll without dispatching to the list.
            if steps_below(&measured_scroll) != has_more_steps {
                let weak = weak.clone();
                window.on_next_frame(move |_, cx| {
                    weak.update(cx, |_, cx| cx.notify()).ok();
                });
            }
        })
        .w_full()
        .min_h_0()
        .when(view.fallback_scroll.1.get(), |content| content.flex_none())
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

fn steps_below(scroll: &gpui::ScrollHandle) -> bool {
    let max = scroll.max_offset().y;
    max > px(0.) && scroll.offset().y > -max
}

fn render_ready_plan(
    view: &SeatTodoView,
    plan: &TodoPlanPages,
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
