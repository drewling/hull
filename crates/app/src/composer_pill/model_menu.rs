//! Model rows retain the exact saved route target rather than inferring a model.
#[cfg(test)]
mod tests;
use gpui::{Styled, div, prelude::*, px};
use gpui_component::menu::PopupMenuItem;

use super::{ModelChoiceListener, ModelPickerChoice};
use crate::theme::{META_SIZE, Theme, spacing};

pub(super) fn status_item(status: String, theme: &Theme) -> PopupMenuItem {
    let text_muted = theme.text_muted;
    PopupMenuItem::element(move |_, _| {
        div()
            .flex_1()
            .min_w_0()
            .whitespace_normal()
            .py(px(spacing::XS))
            .text_size(px(META_SIZE))
            .text_color(text_muted)
            .aria_label(status.clone())
            .child(status.clone())
    })
    .disabled(true)
}

pub(super) fn choice_item(
    choice: ModelPickerChoice,
    handler: Option<ModelChoiceListener>,
    theme: &Theme,
) -> PopupMenuItem {
    let disabled = choice.disabled_reason.is_some() || choice.target.is_none();
    let detail = choice
        .disabled_reason
        .map_or(choice.detail.clone(), |reason| {
            format!("{} · {reason}", choice.detail)
        });
    let label = choice.label;
    let accessible_label = format!("{label}, {detail}");
    let text_muted = theme.text_muted;
    let item = PopupMenuItem::element(move |_, _| {
        div()
            .id(accessible_label.clone())
            .flex()
            .flex_1()
            .min_w_0()
            .flex_col()
            .whitespace_normal()
            .py(px(spacing::XS))
            .aria_label(accessible_label.clone())
            .child(label.clone())
            .child(
                div()
                    .min_w_0()
                    .text_size(px(META_SIZE))
                    .text_color(text_muted)
                    .child(detail.clone()),
            )
    })
    .checked(choice.selected)
    .disabled(disabled);
    if disabled {
        return item;
    }
    if let (Some(target), Some(handler)) = (choice.target, handler) {
        item.on_click(move |_, window, cx| handler(&target, window, cx))
    } else {
        item
    }
}
