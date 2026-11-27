use std::{cell::Cell, rc::Rc};

use gpui::{
    Context, InteractiveElement, IntoElement, Pixels, Render, Styled, Window, div, prelude::*, px,
};

use super::SeatView;
use crate::theme::{
    ActiveHullTheme as _, FILE_DIVIDER_HIT_WIDTH, FILE_DIVIDER_LINE_WIDTH, FILE_TREE_MIN_WIDTH,
    FILE_VIEWER_MIN_WIDTH, FILE_VIEWER_NARROW_WINDOW, spacing,
};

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
    pub(super) fn file_divider(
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
        let theme = cx.hull_theme();
        let focused = focus.is_focused(window);
        let line = if focused { theme.focus } else { theme.border };
        let focus = focus.clone();
        let start = Rc::new(Cell::new(Pixels::ZERO));
        div()
            .id(id)
            .debug_selector(move || id.to_owned())
            .role(gpui::Role::Splitter)
            .aria_label(label)
            .track_focus(&focus)
            .tab_stop(true)
            .occlude()
            .w(px(FILE_DIVIDER_HIT_WIDTH))
            .h_full()
            .flex_none()
            .flex()
            .justify_center()
            .cursor_col_resize()
            .group(id)
            .child(
                div()
                    .id("line")
                    .flex_none()
                    .w(px(FILE_DIVIDER_LINE_WIDTH))
                    .h_full()
                    .bg(line)
                    .when(!focused, |line| {
                        line.group_hover(id, |line| line.bg(theme.border_strong))
                    })
                    .group_active(id, |line| line.bg(theme.focus)),
            )
            .on_mouse_down(gpui::MouseButton::Left, move |_, window, cx| {
                focus.focus(window, cx)
            })
            .on_drag(FileResize { divider, start }, |drag, offset, window, cx| {
                drag.start
                    .set(window.mouse_position().x - offset.x + px(FILE_DIVIDER_HIT_WIDTH / 2.));
                cx.new(|_| drag.clone())
            })
            .on_key_down(
                cx.listener(move |view, event: &gpui::KeyDownEvent, window, cx| {
                    if event.keystroke.modifiers != gpui::Modifiers::default() {
                        return;
                    }
                    let delta = match event.keystroke.key.as_str() {
                        "left" => -spacing::SM,
                        "right" => spacing::SM,
                        _ => return,
                    };
                    view.resize_file_divider(divider, delta, window, cx);
                    cx.stop_propagation();
                    window.prevent_default();
                }),
            )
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
                let pane = if viewport < FILE_VIEWER_NARROW_WINDOW {
                    viewport
                } else {
                    self.file_panel_width(FileDivider::Viewer, window)
                };
                (FILE_TREE_MIN_WIDTH, pane * 0.75)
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
