//! What this design system paints inside a resize handle.
//!
//! Base owns the band, the cursor and the drag; everything here is appearance.
//! A divider rests as a quiet hairline with a muted grip when engaged.

use std::rc::Rc;

use gpui::{
    AnyElement, App, Axis, ElementId, InteractiveElement as _, IntoElement, ParentElement as _,
    Render, Styled as _, Window,
    deferred, div, prelude::FluentBuilder as _, px,
};
use gpui_base::{ResizeHandleContext, ResizeHandleRenderer, ResizeHandleState, Transition, transition};

pub use gpui_base::{
    HandleEdge, ResizablePanel, ResizablePanelEvent, ResizablePanelGroup, ResizableState,
    ResizeHandle, resizable_panel,
};

use crate::theme::ActiveTheme as _;

/// Create a [`ResizablePanelGroup`] with horizontal resizing.
pub fn h_resizable(id: impl Into<ElementId>) -> ResizablePanelGroup {
    gpui_base::h_resizable(id).with_handle_appearance(resize_handle_appearance(false))
}

/// Create a [`ResizablePanelGroup`] with vertical resizing.
pub fn v_resizable(id: impl Into<ElementId>) -> ResizablePanelGroup {
    gpui_base::v_resizable(id).with_handle_appearance(resize_handle_appearance(false))
}

/// Create a standalone [`ResizeHandle`] wearing this design system's divider,
/// for an edge no [`ResizablePanelGroup`] owns -- an application's sidebar,
/// say. What the drag resizes is the caller's; see
/// [`gpui_base::resize_handle`].
pub fn resize_handle<T: 'static, E: 'static + Render>(
    id: impl Into<ElementId>,
    axis: Axis,
) -> ResizeHandle<T, E> {
    gpui_base::resize_handle(id, axis).with_appearance(resize_handle_appearance(false))
}

/// This design system's divider appearance, for a handle that base does not
/// already hand it — a dock edge, or a hand-rolled handle in an application.
pub fn resize_handle_appearance(keyboard_focused: bool) -> ResizeHandleRenderer {
    Rc::new(move |handle, window, cx| {
        Some(render_resize_handle(handle, keyboard_focused, window, cx))
    })
}

/// The shared divider hairline and its engagement grip.
pub(crate) fn render_resize_handle(
    handle: &ResizeHandleContext,
    keyboard_focused: bool,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let (length, opacity) = match handle.state() {
        ResizeHandleState::Idle if keyboard_focused => (px(20.), 0.6),
        ResizeHandleState::Idle => (px(0.), 0.),
        ResizeHandleState::Hovered => (px(20.), 0.35),
        ResizeHandleState::Pressed => (px(28.), 0.6),
        ResizeHandleState::Dragging => (px(44.), 0.9),
    };
    let motion = cx.theme().motion_tokens();
    let policy = Transition::new(motion.duration_fast).easing(motion.easing_move.clone());
    let length = transition("resizable-handle-indicator-length", length, policy.clone(), window, cx);
    let opacity = transition("resizable-handle-indicator-opacity", opacity, policy, window, cx)
        .clamp(0., 1.);
    let length = if keyboard_focused { length.max(px(20.)) } else { length };
    let opacity = if keyboard_focused { opacity.max(0.6) } else { opacity };
    div()
        .flex_none()
        .flex()
        .bg(cx.theme().border)
        .map(|line| match handle.axis() {
            Axis::Horizontal => line.w(px(1.)).h_full().items_center(),
            _ => line.h(px(1.)).w_full().items_start().justify_center(),
        })
        .when(length > px(0.5), |line| {
            let grip = div()
                .flex_none()
                .rounded(cx.theme().radius_full())
                .bg(cx.theme().muted_foreground.opacity(opacity))
                .map(|grip| match handle.axis() {
                    Axis::Horizontal => grip.w(px(3.)).h(length).ml(px(-1.)),
                    _ => grip.h(px(3.)).w(length).mt(px(-1.)),
                })
                .when(keyboard_focused, |grip| {
                    grip.relative().child(
                        div()
                            .debug_selector(|| "resize-keyboard-focus".into())
                            .absolute()
                            .left(px(-2.))
                            .right(px(-2.))
                            .top(px(-2.))
                            .bottom(px(-2.))
                            .border_1()
                            .border_color(cx.theme().ring)
                            .rounded(px(3.5)),
                    )
                });
            line.child(if handle.edge().is_some() {
                deferred(grip).into_any_element()
            } else {
                grip.into_any_element()
            })
        })
        .into_any_element()
}
