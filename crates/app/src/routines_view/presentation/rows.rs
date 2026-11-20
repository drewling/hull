use crate::theme::{ActiveHullTheme as _, spacing};
use gpui::{
    InteractiveElement, IntoElement, ParentElement, StatefulInteractiveElement, Styled, div, px,
};
use gpui_component::{h_flex, tooltip::Tooltip};
use hull_core::RoutineId;

use super::super::ROUTINE_SEAT_MAX_WIDTH;

pub(super) fn compact_routine_row_content(
    title: gpui::AnyElement,
    schedule: gpui::AnyElement,
    status: gpui::AnyElement,
    next: gpui::AnyElement,
    last_run: gpui::AnyElement,
    actions: gpui::AnyElement,
) -> gpui::AnyElement {
    div()
        .w_full()
        .min_w_0()
        .flex()
        .flex_col()
        .items_start()
        .gap(px(spacing::XS))
        .child(
            h_flex()
                .w_full()
                .min_w_0()
                .items_center()
                .gap(px(spacing::XS))
                .child(title)
                .child(actions),
        )
        .child(
            h_flex()
                .w_full()
                .min_w_0()
                .items_center()
                .gap(px(spacing::XS))
                .child(schedule)
                .child(status)
                .child(next),
        )
        .child(last_run)
        .into_any_element()
}

pub(super) fn render_schedule_and_seat(
    schedule: String,
    seat: String,
    routine_id: RoutineId,
    cx: &gpui::App,
) -> gpui::Div {
    let theme = cx.hull_theme();
    let full_schedule = schedule.clone();
    h_flex()
        .min_w_0()
        .flex_1()
        .gap(px(spacing::XS))
        .child(
            div()
                .id(format!("routine-schedule-{routine_id}"))
                .min_w_0()
                .truncate()
                .text_size(px(crate::theme::META_SIZE))
                .text_color(theme.text_muted)
                .child(schedule)
                .tooltip(move |window, cx| Tooltip::new(full_schedule.clone()).build(window, cx)),
        )
        .child(
            div()
                .flex_shrink_0()
                .text_color(theme.text_faint)
                .child("·"),
        )
        .child(
            div()
                .id(format!("routine-seat-{routine_id}"))
                .max_w(px(ROUTINE_SEAT_MAX_WIDTH))
                .min_w_0()
                .truncate()
                .text_size(px(crate::theme::META_SIZE))
                .text_color(theme.text_muted)
                .child(seat.clone())
                .tooltip(move |window, cx| Tooltip::new(seat.clone()).build(window, cx)),
        )
}

pub(super) fn wide_routine_row_content(
    title: gpui::AnyElement,
    schedule: gpui::AnyElement,
    status: gpui::AnyElement,
    next: gpui::AnyElement,
    last_run: gpui::AnyElement,
    actions: gpui::AnyElement,
) -> gpui::AnyElement {
    div()
        .w_full()
        .min_w_0()
        .flex()
        .items_center()
        .gap(px(spacing::SM))
        .child(title)
        .child(schedule)
        .child(
            h_flex()
                .flex_shrink_0()
                .items_center()
                .gap(px(spacing::XS))
                .child(
                    h_flex()
                        .flex_shrink_0()
                        .items_center()
                        .gap(px(spacing::XS))
                        .child(status)
                        .child(next)
                        .child(last_run),
                )
                .child(actions),
        )
        .into_any_element()
}
