use std::{cell::Cell, rc::Rc};

use gpui::{
    Context, FocusHandle, InteractiveElement, IntoElement, KeyBinding, Pixels, Render, Styled,
    Window, div, prelude::*, px,
};
use gpui_component::resizable::ResizeHandle;

use gpui_kit::TestSupportExt;

use super::SeatView;
use crate::components::CHAT_PANE_MIN_WIDTH;
use crate::theme::{FILE_DIVIDER_HIT_WIDTH, spacing};

pub(super) const FILE_VIEWER_MIN_WIDTH: f32 = 240.0;
const FILE_TREE_MIN_WIDTH: f32 = 96.0;

gpui::actions!(hull_file_divider, [ResizeLeft, ResizeRight]);

pub(crate) fn file_divider_bindings() -> [KeyBinding; 2] {
    [
        KeyBinding::new("left", ResizeLeft, Some("FileDivider")),
        KeyBinding::new("right", ResizeRight, Some("FileDivider")),
    ]
}

#[derive(Clone, Copy)]
pub(super) enum FileDivider {
    Viewer,
    Tree,
}

#[derive(Clone)]
struct FileResize {
    divider: FileDivider,
    owner: Option<Rc<()>>,
    start: Rc<Cell<Pixels>>,
}

impl Render for FileResize {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

/// A divider's focusable hit area around a resize handle, shared by the file panels and the
/// Terminal. `handle` adds the caller's drag and pointer behavior.
pub(super) fn resize_divider<T: Clone + Render + 'static, F>(
    id: &'static str,
    label: &'static str,
    axis: gpui::Axis,
    focus: &FocusHandle,
    handle: F,
) -> impl InteractiveElement + Styled + IntoElement + use<T, F>
where
    F: FnOnce(ResizeHandle<T, T>) -> ResizeHandle<T, T>,
{
    let hit = px(FILE_DIVIDER_HIT_WIDTH);
    let focused = focus.clone();
    let base_appearance = gpui_component::resizable::resize_handle_appearance();
    let line = gpui_component::resizable::resize_handle::<T, T>(id, axis)
        .with_appearance(Rc::new(move |handle, window, cx| {
            let keyboard_focused = focused.is_focused(window) && window.last_input_was_keyboard();
            let ring = crate::theme::ActiveHullTheme::hull_theme(cx).focus;
            let line = base_appearance(handle, window, cx);
            Some(
                div()
                    .relative()
                    .when(axis == gpui::Axis::Horizontal, |line| line.h_full())
                    .when(axis == gpui::Axis::Vertical, |line| line.w_full())
                    .children(line)
                    .when(keyboard_focused, |handle| {
                        handle.child(
                            crate::theme::focus_outline(3., -3., ring)
                                .debug_selector(|| "resize-keyboard-focus".into()),
                        )
                    })
                    .into_any_element(),
            )
        }))
        .debug_selector(move || id.to_owned());
    let line = div()
        .absolute()
        .child(handle(line))
        .when(axis == gpui::Axis::Horizontal, |line| {
            line.left(hit / 2.).top_0().h_full()
        })
        .when(axis == gpui::Axis::Vertical, |line| {
            line.top(hit / 2.).left_0().w_full()
        });
    div()
        .id(id)
        .test_support()
        .track_focus(focus)
        .role(gpui::Role::Splitter)
        .aria_label(label)
        .when(axis == gpui::Axis::Horizontal, |area| area.w(hit).h_full())
        .when(axis == gpui::Axis::Vertical, |area| area.h(hit).w_full())
        .child(line)
}

impl SeatView {
    pub(super) fn file_resize_handle(
        &self,
        divider: FileDivider,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let (id, label, focus) = match divider {
            FileDivider::Viewer => (
                "resize-file-viewer",
                "Resize file viewer",
                &self.file_viewer_resize_focus,
            ),
            FileDivider::Tree => (
                "resize-file-tree",
                "Resize project file tree",
                &self.file_tree_resize_focus,
            ),
        };
        let focus = focus.clone();
        let owner = match divider {
            FileDivider::Viewer => Some(self.file_viewer_resize_owner.clone()),
            FileDivider::Tree => self.file_tree.as_ref().map(|tree| tree.identity.clone()),
        };
        let pointer_owner = owner.clone();
        let left_owner = owner.clone();
        let right_owner = owner.clone();
        let start = Rc::new(Cell::new(Pixels::ZERO));
        let handle_focus = focus.clone();
        let press = cx.listener(move |view, _: &gpui::MouseDownEvent, window, cx| {
            if view.owns_file_divider(divider, pointer_owner.as_ref(), window) {
                handle_focus.focus(window, cx);
            }
        });
        resize_divider(id, label, gpui::Axis::Horizontal, &focus, move |handle| {
            handle
                .on_mouse_down(gpui::MouseButton::Left, press)
                .on_drag(
                    FileResize {
                        divider,
                        owner,
                        start,
                    },
                    |drag, offset, window, cx| {
                        drag.start.set(
                            window.mouse_position().x - offset.x
                                + px((FILE_DIVIDER_HIT_WIDTH + 1.) / 2.),
                        );
                        cx.new(|_| drag.clone())
                    },
                )
        })
        .key_context("FileDivider")
        .relative()
        .flex_none()
        .when(matches!(divider, FileDivider::Tree), |handle| {
            handle
                .absolute()
                .left(px(
                    self.file_panel_width(divider, window) - FILE_DIVIDER_HIT_WIDTH / 2.
                ))
                .top_0()
        })
        .on_action(cx.listener(move |view, _: &ResizeLeft, window, cx| {
            if view.owns_file_divider(divider, left_owner.as_ref(), window) {
                view.resize_file_divider(divider, -spacing::SM, window, cx);
            }
        }))
        .on_action(cx.listener(move |view, _: &ResizeRight, window, cx| {
            if view.owns_file_divider(divider, right_owner.as_ref(), window) {
                view.resize_file_divider(divider, spacing::SM, window, cx);
            }
        }))
    }

    pub(super) fn track_file_resize(&self, panel: gpui::Div, cx: &mut Context<Self>) -> gpui::Div {
        panel.on_drag_move(cx.listener(
            |view, event: &gpui::DragMoveEvent<FileResize>, window, cx| {
                let drag = event.drag(cx);
                if !view.owns_file_divider(drag.divider, drag.owner.as_ref(), window) {
                    return;
                }
                let position = event.event.position.x;
                let delta = f32::from(position - drag.start.replace(position));
                view.resize_file_divider(drag.divider, delta, window, cx);
            },
        ))
    }

    fn owns_file_divider(&self, divider: FileDivider, owner: Option<&Rc<()>>) -> bool {
        if !self.active || self.file_viewer.is_none() {
            return false;
        }
        owner.is_some_and(|owner| match divider {
            FileDivider::Viewer => {
                !self.viewer_replaces_chat() && Rc::ptr_eq(owner, &self.file_viewer_resize_owner)
            }
            FileDivider::Tree => self
                .file_tree
                .as_ref()
                .is_some_and(|tree| tree.visible && Rc::ptr_eq(owner, &tree.identity)),
        })
    }

    /// Whether the seat pane is too narrow for the chat and the viewer side by side.
    /// Unmeasured (first frame) counts as wide.
    pub(super) fn viewer_replaces_chat(&self) -> bool {
        let pane = self.pane_width.get();
        pane > 0. && pane < CHAT_PANE_MIN_WIDTH + FILE_VIEWER_MIN_WIDTH
    }

    pub(super) fn file_panel_width(&self, divider: FileDivider, window: &Window) -> f32 {
        let width = match divider {
            FileDivider::Viewer => self.file_viewer_width,
            FileDivider::Tree => self.file_tree_width,
        };
        self.clamp_file_panel_width(divider, width, window)
    }

    fn clamp_file_panel_width(&self, divider: FileDivider, width: f32, window: &Window) -> f32 {
        let pane = self.pane_width.get();
        let (minimum, maximum) = match divider {
            FileDivider::Viewer => (
                FILE_VIEWER_MIN_WIDTH,
                // The chat pane never gives way to the viewer; narrower panes show the viewer alone.
                (pane * 0.75).min(pane - CHAT_PANE_MIN_WIDTH),
            ),
            FileDivider::Tree => {
                let maximum = if self.viewer_replaces_chat() {
                    // The narrow viewer replaces chat. Leave space for its reading pane.
                    (pane * 0.75).min(pane - FILE_VIEWER_MIN_WIDTH - FILE_DIVIDER_HIT_WIDTH)
                } else {
                    self.file_panel_width(FileDivider::Viewer, window) * 0.75
                };
                (FILE_TREE_MIN_WIDTH, maximum)
            }
        };
        width.clamp(minimum, maximum.max(minimum))
    }

    fn resize_file_divider(
        &mut self,
        divider: FileDivider,
        delta: f32,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let width = self.file_panel_width(divider, window);
        match divider {
            FileDivider::Viewer => {
                self.file_viewer_width =
                    self.clamp_file_panel_width(divider, width - delta, window);
            }
            FileDivider::Tree => {
                self.file_tree_width = self.clamp_file_panel_width(divider, width + delta, window);
            }
        }
        cx.notify();
    }
}
