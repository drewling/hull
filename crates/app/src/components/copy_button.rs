use crate::theme::ActiveHullTheme as _;
use gpui::{App, ClipboardItem, Window, prelude::*};
use gpui_component::{Icon, IconName, Sizable as _, button::Button};

/// Quiet icon-only Copy button for message and code actions. The icon turns into a check while
/// `copied` is true. `on_copy` runs after the text is on the clipboard.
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
    crate::components::action_button_with_style(
        id,
        crate::components::ActionButtonStyle::icon(
            crate::components::ButtonTone::Default,
            crate::components::ButtonSize::Compact,
        ),
    )
    .debug_selector(move || selector.clone())
    .child(
        Icon::new(if copied {
            IconName::Check
        } else {
            IconName::Copy
        })
        .with_size(gpui::px(14.0))
        .text_color(theme.text_muted),
    )
    .accessibility_label(accessible_label)
    .tooltip(if copied { "Copied" } else { "Copy" })
    .on_click(move |_, window, cx| {
        cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
        on_copy(window, cx);
    })
}
