use crate::theme::{ActiveHullTheme as _, spacing};
use gpui::prelude::FluentBuilder as _;
use gpui::{
    InteractiveElement, IntoElement, ParentElement, StatefulInteractiveElement, Styled, div, px,
};
use gpui_component::tooltip::ManagedTooltipExt as _;
use gpui_component::{h_flex, tooltip::Tooltip};
use hull_core::{RoutineId, SeatId};

const ROUTINE_METADATA_CONTENT_MAX_WIDTH: f32 = 190.0;

pub(super) struct RoutineRowContent {
    pub(super) title: gpui::AnyElement,
    pub(super) seat: gpui::AnyElement,
    pub(super) status: gpui::AnyElement,
    pub(super) schedule: gpui::AnyElement,
    pub(super) next: gpui::AnyElement,
    pub(super) last_run: gpui::AnyElement,
    pub(super) last_label: &'static str,
    pub(super) last_icon: gpui_kit::assets::IconName,
    pub(super) actions: gpui::AnyElement,
}

pub(super) fn routine_row_content(content: RoutineRowContent, cx: &gpui::App) -> gpui::AnyElement {
    let theme = cx.hull_theme();
    div()
        .w_full()
        .min_w_0()
        .flex()
        .flex_col()
        .child(
            h_flex()
                .w_full()
                .min_w_0()
                .items_start()
                .gap(px(spacing::XS))
                .pb(px(spacing::SM - spacing::XXXS))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(spacing::ICON_GAP))
                        .child(content.title)
                        .child(
                            h_flex()
                                .min_w_0()
                                .flex_wrap()
                                .items_center()
                                .gap(px(spacing::XXS))
                                .child(content.seat)
                                .child(content.status),
                        ),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .mt(px(spacing::XXS))
                        .child(content.actions),
                ),
        )
        .child(
            div()
                .mx(px(-spacing::MD))
                .border_b_1()
                .border_color(theme.border),
        )
        .child(
            h_flex()
                .w_full()
                .items_start()
                .gap(px(spacing::MD))
                .pt(px(spacing::SM))
                .child(metadata_column(
                    "Schedule",
                    gpui_kit::assets::IconName::CalendarClock,
                    content.schedule,
                    cx,
                ))
                .child(metadata_column(
                    "Next run",
                    gpui_kit::assets::IconName::Timer,
                    content.next,
                    cx,
                ))
                .child(metadata_column(
                    content.last_label,
                    content.last_icon,
                    content.last_run,
                    cx,
                )),
        )
        .into_any_element()
}

fn metadata_column(
    label: &'static str,
    icon: gpui_kit::assets::IconName,
    value: gpui::AnyElement,
    cx: &gpui::App,
) -> gpui::Div {
    div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(spacing::XXS + spacing::XXXS))
        .child(
            h_flex()
                .items_center()
                .max_w(px(ROUTINE_METADATA_CONTENT_MAX_WIDTH))
                .gap(px(spacing::XXS))
                .text_size(px(crate::theme::LABEL_SIZE))
                .line_height(px(crate::theme::LABEL_LINE_HEIGHT))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(cx.hull_theme().text_muted)
                .child(
                    gpui_component::Icon::new(icon)
                        .size(px(crate::theme::META_SIZE))
                        .text_color(cx.hull_theme().text_muted),
                )
                .child(label),
        )
        .child(
            div()
                .min_w_0()
                .max_w(px(ROUTINE_METADATA_CONTENT_MAX_WIDTH))
                .child(value),
        )
}

pub(super) fn render_seat(
    seat: Option<&(String, Option<String>)>,
    seat_id: SeatId,
    routine_id: RoutineId,
    cx: &gpui::App,
) -> gpui::Div {
    let theme = cx.hull_theme();
    let name = seat.map_or_else(|| "Seat removed".to_owned(), |(name, _)| name.clone());
    let (path, tone) =
        crate::seat_symbol::seat_icon(seat_id, seat.and_then(|(_, icon)| icon.as_deref()));
    h_flex()
        .min_w_0()
        .items_center()
        .gap(px(spacing::XXS + spacing::XXXS))
        .when(seat.is_some(), |row| {
            row.child(
                gpui::svg()
                    .path(path)
                    .size(px(crate::theme::INLINE_ICON_SIZE))
                    .text_color(crate::seat_symbol::seat_tone(&theme, tone)),
            )
        })
        .child(
            div()
                .id(format!("routine-seat-{routine_id}"))
                .min_w_0()
                .text_size(px(crate::theme::META_SIZE))
                .line_height(px(crate::theme::BODY_LINE_HEIGHT))
                .text_color(theme.text_muted)
                .child(name.clone())
                .managed_tooltip(move |window, cx| Tooltip::new(name.clone()).build(window, cx)),
        )
}

pub(super) fn render_schedule(
    schedule: String,
    routine_id: RoutineId,
    cx: &gpui::App,
) -> gpui::Div {
    let theme = cx.hull_theme();
    let full_schedule = schedule.clone();
    h_flex().min_w_0().items_start().child(
        div()
            .id(format!("routine-schedule-{routine_id}"))
            .min_w_0()
            .text_size(px(crate::theme::META_SIZE))
            .line_height(px(crate::theme::BODY_LINE_HEIGHT))
            .text_color(theme.text)
            .child(schedule)
            .managed_tooltip(move |window, cx| {
                Tooltip::new(full_schedule.clone()).build(window, cx)
            }),
    )
}
