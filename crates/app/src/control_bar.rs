//! Control-state presentation. Actions are wired by the owning `SeatView` entity.

use gpui::{
    ClickEvent, InteractiveElement, IntoElement, ParentElement, StatefulInteractiveElement, Styled,
    Window, div, px,
};
use gpui_component::tooltip::Tooltip;

use crate::{
    seat_view::ControlPresentation,
    theme::{CONTROL_HEIGHT, CONTROL_RADIUS, META_SIZE, Theme, spacing},
};

pub(crate) fn render(
    presentation: ControlPresentation,
    theme: &Theme,
    on_action: impl Fn(&ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    let (status, action) = match presentation {
        ControlPresentation::Observing => ("Observing · read-only", Some("Take control")),
        ControlPresentation::TakingControl => ("Taking control...", None),
        ControlPresentation::ControlReady => (
            "Seat stopped. Select Take control to confirm.",
            Some("Take control"),
        ),
        ControlPresentation::YouHaveControl => (
            "You have control · automatic delivery paused",
            Some("Hand back"),
        ),
        ControlPresentation::HandingBack => ("Handing back...", None),
        ControlPresentation::Blocked => (
            "Control is protected · waiting for the seat to stop",
            Some("Retry"),
        ),
    };
    let mut bar = div()
        .h(px(40.))
        .w_full()
        .px(px(spacing::MD))
        .flex()
        .items_center()
        .gap(px(spacing::XS))
        .bg(theme.surface)
        .border_t_1()
        .border_color(theme.border)
        .child(
            div()
                .flex_1()
                .text_size(px(META_SIZE))
                .text_color(theme.text_muted)
                .child(status),
        );
    if let Some(label) = action {
        bar = bar.child(
            div()
                .id(label)
                .h(px(CONTROL_HEIGHT))
                .px(px(spacing::SM))
                .flex()
                .items_center()
                .rounded(px(CONTROL_RADIUS))
                .border_1()
                .border_color(theme.border)
                .text_size(px(META_SIZE))
                .text_color(theme.text)
                .child(label)
                .focusable()
                .debug_selector(|| "seat-control-action".into())
                .tooltip(move |window, cx| Tooltip::new(format!("{label} (⌘⇧T)")).build(window, cx))
                .on_click(on_action),
        );
    }
    bar
}
