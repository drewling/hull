use crate::theme::ActiveHullTheme as _;
use gpui::{
    ElementId, InteractiveElement, IntoElement, ParentElement, StatefulInteractiveElement, Styled,
    div, px,
};
use gpui_component::tooltip::Tooltip;

use crate::{
    theme::{CHIP_HEIGHT, META_SIZE, STATUS_DOT_SIZE, spacing},
    view_model::AppSeatStatus,
};

/// Compact, non-interactive seat status for project and seat overview rows.
pub(crate) fn status_chip(
    status: AppSeatStatus,
    id: impl Into<ElementId>,
    cx: &gpui::App,
) -> impl IntoElement {
    let theme = cx.hull_theme();
    let description = match status {
        AppSeatStatus::Running => "Seat is working.",
        AppSeatStatus::Waiting => "Seat is waiting.",
        AppSeatStatus::Idle => "Seat is idle.",
        AppSeatStatus::Failed => "The seat's latest run failed.",
        AppSeatStatus::Stale => "This seat hasn't checked in recently.",
        AppSeatStatus::Unknown => "Seat status is unavailable.",
    };
    let mark_color = theme.status_mark_color(status, theme.increase_contrast);
    let chip = div()
        .id(id)
        .h(px(CHIP_HEIGHT))
        .px(px(spacing::SM))
        .flex()
        .flex_none()
        .items_center()
        .gap(px(spacing::XS))
        .rounded_full()
        .bg(theme.surface)
        .text_size(px(META_SIZE))
        .text_color(theme.text_muted)
        .child(
            div()
                .size(px(STATUS_DOT_SIZE))
                .flex_none()
                .rounded_full()
                .bg(mark_color),
        )
        .child(status.label())
        .role(gpui::Role::Status);
    let chip = if status == AppSeatStatus::Stale {
        chip.aria_label(format!("{}. {description}", status.label()))
    } else {
        chip.aria_label(status.label())
            .aria_description(description)
    };
    chip.tooltip(move |window, cx| Tooltip::new(description).build(window, cx))
}
