use crate::theme::ActiveHullTheme as _;
use gpui::{IntoElement, SharedString, Styled, px};
use gpui_component::text::{TextView, TextViewStyle};

use crate::theme::BODY_SIZE;

/// Rendered Markdown for assistant replies: bold, italics, lists, links and inline code instead of
/// raw asterisks. Selectable so text can still be copied by hand.
pub(crate) fn markdown_text(
    id: impl Into<gpui::ElementId>,
    text: impl Into<SharedString>,
    muted: bool,
    cx: &gpui::App,
) -> impl IntoElement {
    let theme = cx.hull_theme();
    TextView::markdown(id, text)
        .style(TextViewStyle::default().paragraph_gap(gpui::rems(0.5)))
        .selectable(true)
        .text_size(px(BODY_SIZE))
        .text_color(if muted { theme.text_muted } else { theme.text })
}
