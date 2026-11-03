use gpui::{FontWeight, IntoElement, div, prelude::*, px};

mod copy_button;
mod list_state;
mod markdown;
mod status_chip;

pub(crate) use copy_button::copy_button;
pub(crate) use list_state::{
    empty_state, empty_state_note, error_state, error_state_with_debug_selector, loading_state,
};
pub(crate) use markdown::markdown_text;
pub(crate) use status_chip::{status_chip, status_chip_with_label};

pub(crate) fn page_title(text: impl IntoElement) -> gpui::Div {
    div()
        .text_size(px(crate::theme::PAGE_TITLE_SIZE))
        .line_height(px(crate::theme::PAGE_TITLE_LINE))
        .font_weight(FontWeight::SEMIBOLD)
        .child(text)
}
