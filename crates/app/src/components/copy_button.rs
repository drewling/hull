use gpui::{App, ClipboardItem, Window, prelude::*};
use gpui_component::{IconName, button::Button};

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
    let selector = id.clone();
    crate::components::quiet_icon_action(
        id,
        if copied {
            IconName::Check
        } else {
            IconName::Copy
        },
        (if copied { "Copied" } else { "Copy" }, accessible_label),
        cx,
    )
    .debug_selector(move || selector.clone())
    .on_click(move |_, window, cx| {
        cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
        on_copy(window, cx);
    })
}
