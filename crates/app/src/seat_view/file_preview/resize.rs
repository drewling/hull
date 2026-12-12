use std::{cell::Cell, rc::Rc};

use gpui::{
    Context, FocusHandle, InteractiveElement, IntoElement, KeyBinding, Pixels, Render, Styled,
    Window, div, prelude::*, px,
};
use gpui_component::{ElementExt as _, resizable::ResizeHandle};

use gpui_kit::TestSupportExt;

use super::FilePreview;
use crate::theme::{ActiveHullTheme as _, FILE_DIVIDER_HIT_WIDTH, spacing};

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

/// A divider's focusable hit area around the stock resize handle, shared by the file panels, the
/// Terminal and the team tiles. It draws the sidebar divider's line, rotated for horizontal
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

impl FilePreview {
    /// Lays out the host's content with the panel beside it. A pane too narrow for both shows
    /// the open panel alone. Escape closes the panel before the host sees it.
    pub(crate) fn render_split(
        &mut self,
        host: gpui::AnyElement,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let viewer_open = self.file_viewer.is_some();
        let narrow = self.viewer_replaces_host();
        if viewer_open || narrow {
            // A file that opens mid-close wins over the panel that was shutting.
            self.closing = None;
        }
        let entity = cx.entity();
        self.track_file_resize(div().relative().w_full().flex_1().min_h_0().flex(), cx)
            .on_prepaint(move |bounds, window, cx| {
                let width = f32::from(bounds.size.width);
                entity.update(cx, |view, cx| {
                    if view.pane_width.replace(width) != width {
                        // The viewer now replaces the host: keep focus out of the hidden pane.
                        if view.file_viewer.is_some()
                            && view.viewer_replaces_host()
                            && (view.file_viewer_resize_focus.is_focused(window)
                                || view.host_focus.contains_focused(window, cx))
                        {
                            view.file_panel_focus.focus(window, cx);
                        }
                        // A notify during drawing schedules no frame, so lay out again on the
                        // next one with the width just measured.
                        let id = cx.entity_id();
                        window.on_next_frame(move |_, cx| cx.notify(id));
                    }
                });
            })
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                if this.file_viewer.is_some()
                    && event.keystroke.key.eq_ignore_ascii_case("escape")
                    && event.keystroke.modifiers == gpui::Modifiers::default()
                {
                    this.close_file_viewer(window, cx);
                    cx.stop_propagation();
                }
            }))
            .when(!narrow || !viewer_open, |view| view.child(host))
            .when(narrow && viewer_open, |view| {
                view.child(self.render_file_viewer(true, window, cx))
            })
            .when(!narrow, |view| {
                // A panel handed over from another view draws fully open once, then shuts.
                let first_draw = self
                    .closing
                    .as_ref()
                    .is_some_and(|closing| !closing.started);
                let progress = crate::interaction_motion::panel_progress(
                    "file-viewer-split",
                    viewer_open || first_draw,
                    window,
                    cx,
                );
                if first_draw {
                    if let Some(closing) = &mut self.closing {
                        closing.started = true;
                    }
                    window.request_animation_frame();
                } else if !viewer_open && progress <= 0. {
                    self.closing = None;
                }
                let divider = FileDivider::Viewer;
                let width = self.file_panel_width(divider, window);
                let closing = self.closing.is_some();
                view.when(viewer_open || closing || progress > 0., |view| {
                    view.child(
                        div()
                            .w(px(width * progress))
                            .min_w_0()
                            .h_full()
                            .flex_none()
                            .flex()
                            .justify_end()
                            .overflow_hidden()
                            .when(viewer_open, |clip| {
                                clip.child(self.render_file_viewer(false, window, cx))
                            })
                            .when(!viewer_open && closing, |clip| {
                                clip.child(self.render_closing_viewer(window, cx))
                            }),
                    )
                    .when(viewer_open, |view| {
                        view.child(
                            div()
                                .absolute()
                                .right_0()
                                .top_0()
                                .w(px(width * progress + FILE_DIVIDER_HIT_WIDTH / 2.))
                                .h_full()
                                .overflow_hidden()
                                .child(
                                    div()
                                        .absolute()
                                        .right(px(width - FILE_DIVIDER_HIT_WIDTH / 2.))
                                        .top_0()
                                        .h_full()
                                        .child(self.file_resize_handle(divider, window, cx)),
                                ),
                        )
                    })
                })
            })
    }

    /// The outgoing panel, drawn as it was and covered so it cannot be clicked while it shrinks.
    fn render_closing_viewer(&mut self, window: &mut Window, cx: &mut Context<Self>) -> gpui::Div {
        let Some(closing) = self.closing.take() else {
            return div();
        };
        self.file_viewer = Some(closing.viewer);
        self.file_tree = closing.tree;
        let panel = self
            .render_file_viewer(false, window, cx)
            .into_any_element();
        if let Some(viewer) = self.file_viewer.take() {
            self.closing = Some(super::Closing {
                viewer,
                tree: self.file_tree.take(),
                started: true,
            });
        }
        div()
            .relative()
            .h_full()
            .flex_none()
            .child(panel)
            .child(div().absolute().size_full().top_0().left_0().occlude())
    }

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
            if view.owns_file_divider(divider, pointer_owner.as_ref()) {
                handle_focus.focus(window, cx);
            }
        });
        resize_divider(
            id,
            label,
            gpui::Axis::Horizontal,
            &focus,
            window,
            cx,
            move |handle| {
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
            },
        )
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
            if view.owns_file_divider(divider, left_owner.as_ref()) {
                view.resize_file_divider(divider, -spacing::SM, window, cx);
            }
        }))
        .on_action(cx.listener(move |view, _: &ResizeRight, window, cx| {
            if view.owns_file_divider(divider, right_owner.as_ref()) {
                view.resize_file_divider(divider, spacing::SM, window, cx);
            }
        }))
    }

    fn track_file_resize(&self, panel: gpui::Div, cx: &mut Context<Self>) -> gpui::Div {
        panel.on_drag_move(cx.listener(
            |view, event: &gpui::DragMoveEvent<FileResize>, window, cx| {
                let drag = event.drag(cx);
                if !view.owns_file_divider(drag.divider, drag.owner.as_ref()) {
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
                !self.viewer_replaces_host() && Rc::ptr_eq(owner, &self.file_viewer_resize_owner)
            }
            FileDivider::Tree => self
                .file_tree
                .as_ref()
                .is_some_and(|tree| tree.visible && Rc::ptr_eq(owner, &tree.identity)),
        })
    }

    /// Whether the pane is too narrow for the host's content and the viewer side by side.
    /// Unmeasured (first frame) counts as wide.
    pub(crate) fn viewer_replaces_host(&self) -> bool {
        let pane = self.pane_width.get();
        pane > 0. && pane < self.host_min_width + FILE_VIEWER_MIN_WIDTH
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
                // The host never gives way to the viewer; narrower panes show the viewer alone.
                (pane * 0.75).min(pane - self.host_min_width),
            ),
            FileDivider::Tree => {
                let maximum = if self.viewer_replaces_host() {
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
