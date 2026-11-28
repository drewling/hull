//! What this design system paints inside a resize handle.
//!
//! Base owns the band, the cursor and the drag; everything here is appearance.
//! A divider rests as a quiet hairline and uses the accent when engaged.

use std::rc::Rc;

use gpui::{
    AnyElement, App, Axis, ElementId, IntoElement, Render, Styled as _, Window, div,
    prelude::FluentBuilder as _, px,
};
use gpui_base::{ResizeHandleContext, ResizeHandleRenderer, ResizeHandleState};

pub use gpui_base::{
    HandleEdge, ResizablePanel, ResizablePanelEvent, ResizablePanelGroup, ResizableState,
    ResizeHandle, resizable_panel,
};

use crate::theme::ActiveTheme as _;

/// Create a [`ResizablePanelGroup`] with horizontal resizing.
pub fn h_resizable(id: impl Into<ElementId>) -> ResizablePanelGroup {
    gpui_base::h_resizable(id).with_handle_appearance(resize_handle_appearance())
}

/// Create a [`ResizablePanelGroup`] with vertical resizing.
pub fn v_resizable(id: impl Into<ElementId>) -> ResizablePanelGroup {
    gpui_base::v_resizable(id).with_handle_appearance(resize_handle_appearance())
}

/// Create a standalone [`ResizeHandle`] wearing this design system's divider,
/// for an edge no [`ResizablePanelGroup`] owns -- an application's sidebar,
/// say. What the drag resizes is the caller's; see
/// [`gpui_base::resize_handle`].
pub fn resize_handle<T: 'static, E: 'static + Render>(
    id: impl Into<ElementId>,
    axis: Axis,
) -> ResizeHandle<T, E> {
    gpui_base::resize_handle(id, axis).with_appearance(resize_handle_appearance())
}

/// This design system's divider appearance, for a handle that base does not
/// already hand it — a dock edge, or a hand-rolled handle in an application.
pub fn resize_handle_appearance() -> ResizeHandleRenderer {
    Rc::new(|handle, window, cx| Some(render_resize_handle(handle, window, cx)))
}

/// The shared divider hairline.
pub(crate) fn render_resize_handle(
    handle: &ResizeHandleContext,
    _: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let color = if handle.state() == ResizeHandleState::Idle {
        cx.theme().border
    } else {
        cx.theme().primary
    };
    div()
        .flex_none()
        .bg(color)
        .map(|line| match handle.axis() {
            Axis::Horizontal => line.w(px(1.)).h_full(),
            _ => line.h(px(1.)).w_full(),
        })
        .into_any_element()
}
