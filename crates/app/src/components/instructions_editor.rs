//! The instruction editors' shared textarea and error row (Hull instructions in Settings, seat
//! instructions in its dialog).

use gpui::{
    AnyElement, App, IntoElement, ParentElement as _, SharedString, Styled as _, div, prelude::*,
    px,
};
use gpui_component::input::{IndentInline, OutdentInline, Textarea, TextareaState};

use crate::theme::{ActiveHullTheme as _, META_SIZE, spacing};

/// A textarea where Tab and Shift-Tab move focus instead of indenting.
pub(crate) fn instructions_textarea(
    editor: &gpui::Entity<TextareaState>,
    label: &'static str,
    disabled: bool,
    height: f32,
) -> impl IntoElement {
    div()
        .w_full()
        .capture_action(|_: &IndentInline, window, cx| {
            window.focus_next(cx);
            window.prevent_default();
            cx.stop_propagation();
        })
        .capture_action(|_: &OutdentInline, window, cx| {
            window.focus_prev(cx);
            window.prevent_default();
            cx.stop_propagation();
        })
        .child(
            Textarea::new(editor)
                .aria_label(label)
                .disabled(disabled)
                .w_full()
                .h(px(height)),
        )
}

/// A status line in the error colour with an optional recovery action beside it.
pub(crate) fn instructions_error(
    id: &'static str,
    message: &'static str,
    action: Option<AnyElement>,
    cx: &App,
) -> impl IntoElement {
    div()
        .id(SharedString::new_static(id))
        .role(gpui::Role::Status)
        .aria_label(message)
        .flex()
        .items_center()
        .gap(px(spacing::SM))
        .text_size(px(META_SIZE))
        .text_color(cx.hull_theme().status_error)
        .child(message)
        .children(action)
}
