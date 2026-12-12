//! The focusable divider between two panes. The file panels, the Terminal, the team tiles and the
//! sidebar all use it, so keyboard focus, hit area and the accessible name stay the same.

use gpui::{
    FocusHandle, InteractiveElement, IntoElement, KeyBinding, Render, Styled, Window, div,
    prelude::*, px,
};
use gpui_component::resizable::ResizeHandle;
use gpui_kit::TestSupportExt;

use crate::theme::{ActiveHullTheme as _, FILE_DIVIDER_HIT_WIDTH};

gpui::actions!(hull_divider, [ResizeLeft, ResizeRight]);

/// Left and Right resize a vertical divider whose key context is one of these.
pub(crate) fn horizontal_divider_bindings() -> [KeyBinding; 4] {
    [
        KeyBinding::new("left", ResizeLeft, Some("FileDivider")),
        KeyBinding::new("right", ResizeRight, Some("FileDivider")),
        KeyBinding::new("left", ResizeLeft, Some("SidebarDivider")),
        KeyBinding::new("right", ResizeRight, Some("SidebarDivider")),
    ]
}

/// A divider's focusable hit area around the stock resize handle. It draws the one-pixel divider line, rotated for horizontal
/// splits, plus a keyboard focus ring. `handle` adds the caller's drag and pointer behavior.
pub(crate) fn resize_divider<T: Clone + Render + 'static, F>(
    id: &'static str,
    label: &'static str,
    axis: gpui::Axis,
    focus: &FocusHandle,
    window: &Window,
    cx: &gpui::App,
    handle: F,
) -> impl InteractiveElement + Styled + IntoElement + use<T, F>
where
    F: FnOnce(ResizeHandle<T, T>) -> ResizeHandle<T, T>,
{
    let hit = px(FILE_DIVIDER_HIT_WIDTH);
    let horizontal = axis == gpui::Axis::Horizontal;
    let ring = (focus.is_focused(window) && window.last_input_was_keyboard()).then(|| {
        // The ring wraps the one-pixel line the handle draws at the center of the hit area.
        div()
            .absolute()
            .when(horizontal, |anchor| {
                anchor.left(hit / 2.).top_0().w(px(1.)).h_full()
            })
            .when(!horizontal, |anchor| {
                anchor.top(hit / 2.).left_0().h(px(1.)).w_full()
            })
            .child(
                crate::theme::focus_outline(3., -3., cx.hull_theme().focus)
                    .debug_selector(|| "resize-keyboard-focus".into()),
            )
    });
    let line = gpui_component::resizable::resize_handle::<T, T>(id, axis)
        .debug_selector(move || id.to_owned());
    let line = div()
        .absolute()
        .child(handle(line))
        .when(horizontal, |line| line.left(hit / 2.).top_0().h_full())
        .when(!horizontal, |line| line.top(hit / 2.).left_0().w_full());
    div()
        .id(id)
        .test_support()
        .track_focus(focus)
        .role(gpui::Role::Splitter)
        .aria_label(label)
        .when(horizontal, |area| area.w(hit).h_full())
        .when(!horizontal, |area| area.h(hit).w_full())
        .child(line)
        .children(ring)
}
