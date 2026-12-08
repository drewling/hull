//! The "Instructions…" dialog: a project seat's own role prompt.

use gpui::{
    App, AppContext as _, Context, Entity, IntoElement, ParentElement as _, Render, Styled as _,
    Task, Window, div, prelude::*, px,
};
use gpui_component::{
    Disableable as _, WindowExt as _,
    input::{IndentInline, OutdentInline, Textarea, TextareaState},
};
use hull_core::{ProjectId, SeatId};

use crate::components::{ActionSize, ActionVariant, action_button};
use crate::dialogs::WindowDialogExt as _;
use crate::runtime_data::{RuntimeHostData, instructions::InstructionsError};
use crate::theme::{ActiveHullTheme as _, META_SIZE, spacing};

const EDITOR_HEIGHT: f32 = 96.0;

pub(super) struct SeatInstructions {
    data: RuntimeHostData,
    project: ProjectId,
    seat: SeatId,
    editor: Entity<TextareaState>,
    loaded: bool,
    busy: bool,
    error: Option<&'static str>,
    task: Option<Task<()>>,
}

impl SeatInstructions {
    fn load(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (data, project, seat) = (self.data.clone(), self.project, self.seat);
        let handle = window.window_handle();
        self.task = Some(cx.spawn(async move |this, cx| {
            let result = data.seat_role_prompt(project, seat).await;
            cx.update_window(handle, |_, window, cx| {
                this.update(cx, |this, cx| {
                    this.task = None;
                    match result {
                        Ok(prompt) => {
                            this.loaded = true;
                            this.editor.update(cx, |editor, cx| {
                                editor.set_value(prompt.unwrap_or_default(), window, cx);
                                editor.focus(window, cx);
                            });
                        }
                        Err(_) => this.error = Some("Couldn’t read the seat’s instructions."),
                    }
                    cx.notify();
                })
                .ok();
            })
            .ok();
        }));
    }

    /// Saves `prompt`, where `None` (and blank text) clears the seat's instructions, then closes.
    fn save(&mut self, prompt: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy || !self.loaded {
            return;
        }
        let prompt = prompt.filter(|text| !text.trim().is_empty());
        let (data, project, seat) = (self.data.clone(), self.project, self.seat);
        let handle = window.window_handle();
        self.busy = true;
        self.error = None;
        self.task = Some(cx.spawn(async move |this, cx| {
            let result = data.set_seat_role_prompt(project, seat, prompt).await;
            cx.update_window(handle, |_, window, cx| {
                this.update(cx, |this, cx| {
                    this.busy = false;
                    this.task = None;
                    match result {
                        Ok(()) => window.close_dialog(cx),
                        Err(InstructionsError::TooLarge) => {
                            this.error = Some("Instructions are too long.");
                        }
                        Err(_) => this.error = Some("Couldn’t save the seat’s instructions."),
                    }
                    cx.notify();
                })
                .ok();
            })
            .ok();
        }));
        cx.notify();
    }
}

impl Render for SeatInstructions {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.hull_theme();
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(spacing::XS))
            .child(
                div()
                    .w_full()
                    // Textarea binds Tab to indent; in a dialog Tab moves focus instead.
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
                        Textarea::new(&self.editor)
                            .aria_label("Seat instructions")
                            .disabled(!self.loaded || self.busy)
                            .w_full()
                            .h(px(EDITOR_HEIGHT)),
                    ),
            )
            .child(
                div()
                    .text_size(px(META_SIZE))
                    .text_color(theme.text_muted)
                    .child("Added to Hull’s instructions and the project’s AGENTS.md for this seat only."),
            )
            .when_some(self.error, |content, error| {
                content.child(
                    div()
                        .id("seat-instructions-error")
                        .role(gpui::Role::Status)
                        .aria_label(error)
                        .text_size(px(META_SIZE))
                        .text_color(theme.status_error)
                        .child(error),
                )
            })
    }
}

pub(super) fn open(
    data: RuntimeHostData,
    (project, seat, name): (ProjectId, SeatId, &str),
    window: &mut Window,
    cx: &mut App,
) {
    let editor = cx.new(|cx| TextareaState::new(window, cx));
    let view = cx.new(|_| SeatInstructions {
        data,
        project,
        seat,
        editor,
        loaded: false,
        busy: false,
        error: None,
        task: None,
    });
    view.update(cx, |view, cx| view.load(window, cx));
    let title = format!("{name} instructions");
    window.open_owned_dialog(cx, move |dialog, _, app| {
        let state = view.read(app);
        let (ready, busy) = (state.loaded && !state.busy, state.busy);
        let editor = state.editor.clone();
        let (save_view, clear_view) = (view.downgrade(), view.downgrade());
        let save = crate::components::DefaultAction::new(ready, {
            let save_editor = editor.clone();
            move |window, app| {
                let text = save_editor.read(app).value().to_string();
                drop(save_view.update(app, |view, cx| view.save(Some(text), window, cx)));
            }
        });
        let footer = crate::components::dialog_footer(app)
            .child(
                action_button(
                    "clear-seat-instructions",
                    ActionVariant::Quiet,
                    ActionSize::Default,
                )
                .label("Clear")
                .mr_auto()
                .disabled(!ready)
                .on_click(move |_, window, app| {
                    drop(clear_view.update(app, |view, cx| view.save(None, window, cx)));
                }),
            )
            .child(crate::components::dialog_close_action("Cancel", busy))
            .child(save.button("save-seat-instructions").label("Save"));
        dialog
            .title(title.clone())
            .gap(px(crate::components::DIALOG_CONTENT_GAP))
            .width(px(crate::components::STANDARD_DIALOG_WIDTH))
            .overlay_closable(!busy)
            .keyboard(!busy)
            .close_button(false)
            .child(view.clone())
            .footer(footer)
            .on_ok(save.confirm())
    });
}
