use std::{cell::Cell, rc::Rc};

use gpui::{
    Context, InteractiveElement, IntoElement, KeyBinding, Pixels, Render, Styled, Window, div,
    prelude::*, px,
};

use gpui_kit::TestSupportExt;

use super::SeatView;
use crate::theme::{FILE_DIVIDER_HIT_WIDTH, FILE_VIEWER_NARROW_WINDOW, spacing};

const FILE_VIEWER_MIN_WIDTH: f32 = 240.0;
const FILE_TREE_MIN_WIDTH: f32 = 96.0;

gpui::actions!(hull_file_divider, [ResizeLeft, ResizeRight]);

pub(crate) fn file_divider_bindings() -> [KeyBinding; 4] {
    [
        KeyBinding::new("left", ResizeLeft, Some("FileDivider")),
        KeyBinding::new("right", ResizeRight, Some("FileDivider")),
        KeyBinding::new("up", super::terminal::ResizeUp, Some("TerminalDivider")),
        KeyBinding::new("down", super::terminal::ResizeDown, Some("TerminalDivider")),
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
        let focused = focus.clone();
        let base_appearance = gpui_component::resizable::resize_handle_appearance();
        let owner = match divider {
            FileDivider::Viewer => Some(self.file_viewer_resize_owner.clone()),
            FileDivider::Tree => self.file_tree.as_ref().map(|tree| tree.identity.clone()),
        };
        let pointer_owner = owner.clone();
        let left_owner = owner.clone();
        let right_owner = owner.clone();
        let start = Rc::new(Cell::new(Pixels::ZERO));
        div()
            .id(id)
            .test_support()
            .track_focus(&focus)
            .key_context("FileDivider")
            .role(gpui::Role::Splitter)
            .aria_label(label)
            .relative()
            .w(px(FILE_DIVIDER_HIT_WIDTH))
            .h_full()
            .flex_none()
            .when(matches!(divider, FileDivider::Tree), |handle| {
                handle
                    .absolute()
                    .left(px(
                        self.file_panel_width(divider, window) - FILE_DIVIDER_HIT_WIDTH / 2.
                    ))
                    .top_0()
            })
            .child(
                div()
                    .absolute()
                    .left(px(FILE_DIVIDER_HIT_WIDTH / 2.))
                    .top_0()
                    .h_full()
                    .child(
                        gpui_component::resizable::resize_handle::<FileResize, FileResize>(
                            id,
                            gpui::Axis::Horizontal,
                        )
                        .with_appearance(Rc::new(move |handle, window, cx| {
                            let keyboard_focused =
                                focused.is_focused(window) && window.last_input_was_keyboard();
                            let ring = crate::theme::ActiveHullTheme::hull_theme(cx).focus;
                            let line = base_appearance(handle, window, cx);
                            Some(
                                div()
                                    .relative()
                                    .h_full()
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
                        .debug_selector(move || id.to_owned())
                        .on_mouse_down(
                            gpui::MouseButton::Left,
                            cx.listener(move |view, _, window, cx| {
                                if view.owns_file_divider(divider, pointer_owner.as_ref(), window) {
                                    focus.focus(window, cx);
                                }
                            }),
                        )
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
                        ),
                    ),
            )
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

    fn owns_file_divider(
        &self,
        divider: FileDivider,
        owner: Option<&Rc<()>>,
        window: &Window,
    ) -> bool {
        if !self.active || self.file_viewer.is_none() {
            return false;
        }
        owner.is_some_and(|owner| match divider {
            FileDivider::Viewer => {
                window.viewport_size().width >= px(FILE_VIEWER_NARROW_WINDOW)
                    && Rc::ptr_eq(owner, &self.file_viewer_resize_owner)
            }
            FileDivider::Tree => self
                .file_tree
                .as_ref()
                .is_some_and(|tree| tree.visible && Rc::ptr_eq(owner, &tree.identity)),
        })
    }

    pub(super) fn file_panel_width(&self, divider: FileDivider, window: &Window) -> f32 {
        let width = match divider {
            FileDivider::Viewer => self.file_viewer_width,
            FileDivider::Tree => self.file_tree_width,
        };
        self.clamp_file_panel_width(divider, width, window)
    }

    fn clamp_file_panel_width(&self, divider: FileDivider, width: f32, window: &Window) -> f32 {
        let viewport = f32::from(window.viewport_size().width);
        let (minimum, maximum) = match divider {
            FileDivider::Viewer => (
                FILE_VIEWER_MIN_WIDTH,
                (viewport * 0.75)
                    .min(viewport - crate::sidebar::SIDEBAR_MAX_WIDTH - FILE_DIVIDER_HIT_WIDTH),
            ),
            FileDivider::Tree => {
                let maximum = if viewport < FILE_VIEWER_NARROW_WINDOW {
                    // The narrow viewer replaces chat. Leave space for its reading pane.
                    (viewport * 0.75).min(viewport - FILE_VIEWER_MIN_WIDTH - FILE_DIVIDER_HIT_WIDTH)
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
