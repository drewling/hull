use crate::theme::ActiveHullTheme as _;
use gpui::{FontWeight, IntoElement, div, prelude::*, px};
use gpui_component::h_flex;

/// Shared maximum width for chat-aligned surfaces.
pub(crate) const CHAT_COLUMN_MAX_WIDTH: f32 = 720.0;
/// Shared width for confirm and small-form dialogs.
pub(crate) const DIALOG_WIDTH: f32 = 420.0;

mod copy_button;
mod list_state;
mod markdown;
mod status_chip;

pub(crate) use copy_button::copy_button;
pub(crate) use list_state::{
    empty_state, empty_state_note, error_state, error_state_with_debug_selector, loading_state,
};
pub(crate) use markdown::markdown_text;
pub(crate) use status_chip::status_chip;

pub(crate) fn page_title(text: impl IntoElement) -> gpui::Div {
    div()
        .text_size(px(crate::theme::PAGE_TITLE_SIZE))
        .line_height(px(crate::theme::PAGE_TITLE_LINE))
        .font_weight(FontWeight::SEMIBOLD)
        .child(text)
}

pub(crate) fn settings_section(
    title: impl IntoElement,
    subtitle: impl IntoElement,
    trailing: Option<gpui::AnyElement>,
    children: impl IntoElement,
    cx: &gpui::App,
) -> gpui::Div {
    let theme = cx.hull_theme();
    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(crate::theme::spacing::XL))
        .child(
            div()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(crate::theme::spacing::SM))
                .child(
                    h_flex()
                        .w_full()
                        .min_w_0()
                        .items_center()
                        .gap(px(crate::theme::spacing::XS))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_size(px(crate::theme::PAGE_TITLE_SIZE))
                                .line_height(px(crate::theme::PAGE_TITLE_LINE))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.text)
                                .child(title),
                        )
                        .when_some(trailing, gpui::ParentElement::child),
                )
                .child(
                    div()
                        .text_size(px(crate::theme::BODY_SIZE))
                        .text_color(theme.text_muted)
                        .child(subtitle),
                ),
        )
        .child(children)
}

pub(crate) fn section_heading(
    label: impl IntoElement,
    trailing: Option<gpui::AnyElement>,
    cx: &gpui::App,
) -> gpui::Div {
    let theme = cx.hull_theme();
    let label = div()
        .flex_1()
        .min_w_0()
        .text_size(px(crate::theme::META_SIZE))
        .font_weight(FontWeight::MEDIUM)
        .text_color(theme.text_muted)
        .child(label);
    h_flex()
        .w_full()
        .min_w_0()
        .items_center()
        .gap(px(crate::theme::spacing::XS))
        .child(label)
        .when_some(trailing, gpui::ParentElement::child)
}
