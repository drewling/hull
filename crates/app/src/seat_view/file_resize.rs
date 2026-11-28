use std::{cell::Cell, rc::Rc};

use gpui::{
    Context, InteractiveElement, IntoElement, KeyBinding, Pixels, Render, Styled, Window, div,
    prelude::*, px,
};

use gpui_kit::TestSupportExt;

use super::SeatView;
use crate::theme::{
    ActiveHullTheme as _, FILE_DIVIDER_HIT_WIDTH, FILE_VIEWER_NARROW_WINDOW, spacing,
};

const FILE_VIEWER_MIN_WIDTH: f32 = 240.0;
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
        let focused = focus.is_focused(window);
        let focus = focus.clone();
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
            .when(focused, |handle| {
                handle.border_l_1().border_color(cx.hull_theme().focus)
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
                        .debug_selector(move || id.to_owned())
                        .on_mouse_down(gpui::MouseButton::Left, move |_, window, cx| {
                            focus.focus(window, cx)
                        })
                        .on_drag(
                            FileResize { divider, start },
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
                view.resize_file_divider(divider, -spacing::SM, window, cx);
            }))
            .on_action(cx.listener(move |view, _: &ResizeRight, window, cx| {
                view.resize_file_divider(divider, spacing::SM, window, cx);
            }))
    }

    pub(super) fn track_file_resize(&self, panel: gpui::Div, cx: &mut Context<Self>) -> gpui::Div {
        panel.on_drag_move(cx.listener(
            |view, event: &gpui::DragMoveEvent<FileResize>, window, cx| {
                let drag = event.drag(cx);
                let position = event.event.position.x;
                let delta = f32::from(position - drag.start.replace(position));
                view.resize_file_divider(drag.divider, delta, window, cx);
            },
        ))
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
