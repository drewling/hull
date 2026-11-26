use crate::theme::{ActiveHullTheme as _, spacing};
use gpui::{
    InteractiveElement, IntoElement, ParentElement, StatefulInteractiveElement, Styled, div, px,
};
use gpui_component::{h_flex, tooltip::Tooltip};
use hull_core::{RoutineId, SeatId};

pub(super) struct RoutineRowContent {
    pub(super) title: gpui::AnyElement,
    pub(super) schedule: gpui::AnyElement,
    pub(super) status: gpui::AnyElement,
    pub(super) next: gpui::AnyElement,
    pub(super) last_run: gpui::AnyElement,
    pub(super) actions: gpui::AnyElement,
}

pub(super) fn routine_row_content(content: RoutineRowContent) -> gpui::AnyElement {
    h_flex()
        .w_full()
        .min_w_0()
        .items_start()
        .gap(px(spacing::XS))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(spacing::XXS + spacing::XXXS))
                .child(content.title)
                .child(content.schedule)
                .child(
                    h_flex()
                        .min_w_0()
                        .pl(px(crate::theme::INLINE_ICON_SIZE
                            + spacing::XXS
                            + spacing::XXXS))
                        .flex_wrap()
                        .items_center()
                        .gap(px(spacing::XS))
                        .child(content.status)
                        .child(content.next),
                )
                .child(content.last_run),
        )
        .child(
            div()
                .flex_shrink_0()
                .mt(px(spacing::XXS))
                .child(content.actions),
        )
        .into_any_element()
}

pub(super) fn render_schedule_and_seat(
    schedule: String,
    seat: String,
    seat_id: SeatId,
    routine_id: RoutineId,
    cx: &gpui::App,
) -> gpui::Div {
    let theme = cx.hull_theme();
    let full_schedule = schedule.clone();
    let (path, tone) = crate::seat_symbol::seat_symbol(seat_id);
    h_flex()
        .min_w_0()
        .flex_wrap()
        .items_center()
        .gap(px(spacing::XS - spacing::XXXS))
        .child(
            gpui::svg()
                .path("seat/calendar-clock.svg")
                .size(px(crate::theme::INLINE_ICON_SIZE))
                .text_color(theme.text_muted),
        )
        .child(
            div()
                .id(format!("routine-schedule-{routine_id}"))
                .min_w_0()
                .text_size(px(crate::theme::META_SIZE))
                .text_color(theme.text_muted)
                .child(schedule)
                .tooltip(move |window, cx| Tooltip::new(full_schedule.clone()).build(window, cx)),
        )
        .child(
            h_flex()
                .min_w_0()
                .items_center()
                .gap(px(spacing::XXS + spacing::XXXS))
                .child(
                    gpui::svg()
                        .path(path)
                        .size(px(crate::theme::INLINE_ICON_SIZE))
                        .text_color(crate::seat_symbol::seat_tone(&theme, tone)),
                )
                .child(
                    div()
                        .id(format!("routine-seat-{routine_id}"))
                        .min_w_0()
                        .text_size(px(crate::theme::META_SIZE))
                        .text_color(theme.text_muted)
                        .child(seat.clone())
                        .tooltip(move |window, cx| Tooltip::new(seat.clone()).build(window, cx)),
                ),
        )
}
