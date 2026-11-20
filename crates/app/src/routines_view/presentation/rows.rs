use crate::theme::{ActiveHullTheme as _, spacing};
use gpui::{
    InteractiveElement, IntoElement, ParentElement, StatefulInteractiveElement, Styled, div, px,
};
use gpui_component::{h_flex, tooltip::Tooltip};
use hull_core::RoutineId;

use super::super::ROUTINE_SEAT_MAX_WIDTH;

pub(super) struct RoutineRowContent {
    pub(super) title: gpui::AnyElement,
    pub(super) schedule: gpui::AnyElement,
    pub(super) status: gpui::AnyElement,
    pub(super) next: gpui::AnyElement,
    pub(super) last_run: gpui::AnyElement,
    pub(super) actions: gpui::AnyElement,
}

pub(super) fn compact_routine_row_content(content: RoutineRowContent) -> gpui::AnyElement {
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
                .child(content.title)
                .child(content.actions),
        )
        .child(
            h_flex()
                .w_full()
                .min_w_0()
                .items_center()
                .gap(px(spacing::XS))
                .child(content.schedule)
                .child(content.status)
                .child(content.next),
        )
        .child(content.last_run)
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

pub(super) fn wide_routine_row_content(content: RoutineRowContent) -> gpui::AnyElement {
    div()
        .w_full()
        .min_w_0()
        .flex()
        .items_center()
        .gap(px(spacing::SM))
        .child(content.title)
        .child(content.schedule)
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
                        .child(content.status)
                        .child(content.next)
                        .child(content.last_run),
                )
                .child(content.actions),
        )
        .into_any_element()
}
