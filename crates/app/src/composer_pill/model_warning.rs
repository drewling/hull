//! Non-interactive warning under the picker search when some provider models could not be checked.

use crate::theme::ActiveHullTheme as _;
use gpui::{App, IntoElement, div, prelude::*, px};
use gpui_component::{Icon, IconName};

use crate::theme::{META_SIZE, spacing};

const WARNING_ICON_SIZE: f32 = 16.0;

/// The existing warning icon and status text, in error colour. Models that did load stay selectable
/// beneath it; there is no retry control and no provider named.
pub(super) fn discovery_warning(message: &str, cx: &App) -> impl IntoElement + use<> {
    let theme = cx.hull_theme();
    div()
        .id("model-discovery-warning")
        .role(gpui::Role::Status)
        .aria_label(message.to_owned())
        .flex()
        .items_start()
        .gap(px(spacing::XS))
        .px(px(spacing::SM))
        .py(px(spacing::XS))
        .text_size(px(META_SIZE))
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .text_color(theme.status_error)
        .child(
            Icon::new(IconName::TriangleAlert)
                .size(px(WARNING_ICON_SIZE))
                .text_color(theme.status_error),
        )
        .child(
            div()
                .min_w_0()
                .whitespace_normal()
                .child(message.to_owned()),
        )
}
