use crate::theme::ActiveHullTheme as _;
use gpui::{App, ClipboardItem, Window, prelude::*};
use gpui_component::{
    Icon, IconName, Sizable,
    button::{Button, ButtonVariants},
};

/// Quiet Copy action with brief confirmation after text reaches the clipboard.
pub(crate) fn copy_button(
    id: String,
    accessible_label: String,
    text: String,
    copied: bool,
    on_copy: impl Fn(&mut Window, &mut App) + 'static,
    cx: &gpui::App,
) -> Button {
    let theme = cx.hull_theme();
    let selector = id.clone();
    Button::new(id)
        .debug_selector(move || selector.clone())
        .ghost()
        .xsmall()
        .icon(
            Icon::new(if copied {
                IconName::Check
            } else {
                IconName::Copy
            })
            .text_color(theme.text_muted),
        )
        .when(copied, |button| button.label("Copied"))
        .accessibility_label(if copied {
            format!("{accessible_label}, copied")
        } else {
            accessible_label
        })
        .tooltip(if copied { "Copied" } else { "Copy" })
        .on_click(move |_, window, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
            on_copy(window, cx);
        })
}
