//! The "Instructions…" dialog: a project seat's own role prompt.

use gpui::{
    App, AppContext as _, Context, Entity, IntoElement, ParentElement as _, Render, Styled as _,
    Task, Window, div, prelude::*, px,
};
use gpui_component::{Disableable as _, WindowExt as _, input::TextareaState};
use hull_core::{ProjectId, SeatId};

use crate::components::{
    ActionSize, ActionVariant, action_button, instructions_error, instructions_textarea,
};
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
    /// Reads the saved instructions; a failed read leaves Retry beside the error.
    fn load(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.task.is_some() {
            return;
        }
        self.error = None;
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
        cx.notify();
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
            .child(instructions_textarea(
                &self.editor,
                "Seat instructions",
                !self.loaded || self.busy,
                EDITOR_HEIGHT,
            ))
            .child(
                div()
                    .text_size(px(META_SIZE))
                    .text_color(theme.text_muted)
                    .child("Added to Hull’s instructions and the project’s AGENTS.md for this seat only."),
            )
            .when_some(self.error, |content, error| {
                let retry = (!self.loaded).then(|| {
                    action_button(
                        "retry-seat-instructions",
                        ActionVariant::Default,
                        ActionSize::Small,
                    )
                    .label("Retry")
                    .disabled(self.task.is_some())
                    .on_click(cx.listener(|this, _, window, cx| this.load(window, cx)))
                    .into_any_element()
                });
                content.child(instructions_error(
                    "seat-instructions-error",
                    error,
                    retry,
                    cx,
                ))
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

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::VisualTestContext;
    use gpui_component::input::{IndentInline, OutdentInline};

    fn open_view<'a>(
        cx: &'a mut gpui::TestAppContext,
        data: &RuntimeHostData,
        project: ProjectId,
        seat: SeatId,
    ) -> (Entity<SeatInstructions>, &'a mut VisualTestContext) {
        let data = data.clone();
        cx.add_window_view(move |window, cx| {
            let editor = cx.new(|cx| TextareaState::new(window, cx));
            let mut view = SeatInstructions {
                data,
                project,
                seat,
                editor,
                loaded: false,
                busy: false,
                error: None,
                task: None,
            };
            view.load(window, cx);
            view
        })
    }

    #[gpui::test]
    async fn retry_recovers_from_a_failed_read_and_failed_save_keeps_the_draft(
        test_cx: &mut gpui::TestAppContext,
    ) {
        test_cx.executor().allow_parking();
        test_cx.update(crate::theme::init_test_app);
        let (_root, runtime, executor, data) =
            crate::runtime_data::test_support::routed_question_runtime_fixture();
        let (project, seat, other) = (data.project(), SeatId::new(), SeatId::new());
        // The seat does not exist yet, so the first read fails.
        let (view, window) = open_view(test_cx, &data.host_data(), project, seat);
        window
            .condition(&view, |view, _| view.task.is_none() && view.error.is_some())
            .await;
        assert!(!view.read_with(window, |view, _| view.loaded));
        for (id, role) in [(seat, "Review carefully."), (other, "Someone else.")] {
            executor
                .block_on(runtime.create_seat(project, id, "Seat".into(), "worker".into()))
                .unwrap();
            executor
                .block_on(runtime.set_seat_role_prompt(project, id, Some(role.into())))
                .unwrap();
        }

        // Retry twice in a row: the second is ignored while the first is in flight.
        window.update(|window, cx| {
            view.update(cx, |view, cx| {
                view.load(window, cx);
                view.load(window, cx);
            });
        });
        window
            .condition(&view, |view, _| view.loaded && view.task.is_none())
            .await;
        let editor = view.read_with(window, |view, _| view.editor.clone());
        assert_eq!(
            editor.read_with(window, |editor, _| editor.value().to_string()),
            "Review carefully."
        );

        // Tab and Shift-Tab leave the text alone: they move focus instead of indenting.
        window.dispatch_action(IndentInline);
        window.dispatch_action(OutdentInline);
        assert_eq!(
            editor.read_with(window, |editor, _| editor.value().to_string()),
            "Review carefully."
        );

        // A save the runtime rejects keeps the draft and the dialog's state.
        let draft = "x".repeat(hull_core::MAX_SEAT_ROLE_PROMPT_BYTES + 1);
        window.update(|window, cx| {
            editor.update(cx, |editor, cx| editor.set_value(draft.clone(), window, cx));
            view.update(cx, |view, cx| view.save(Some(draft.clone()), window, cx));
        });
        window
            .condition(&view, |view, _| !view.busy && view.error.is_some())
            .await;
        assert_eq!(
            editor.read_with(window, |editor, _| editor.value().len()),
            draft.len()
        );
        assert_eq!(
            executor
                .block_on(runtime.seat_role_prompt(project, seat))
                .unwrap()
                .as_deref(),
            Some("Review carefully.")
        );
    }

    #[gpui::test]
    async fn closing_during_a_retry_drops_the_read(test_cx: &mut gpui::TestAppContext) {
        test_cx.executor().allow_parking();
        test_cx.update(crate::theme::init_test_app);
        let (_root, _runtime, _executor, data) =
            crate::runtime_data::test_support::routed_question_runtime_fixture();
        let (view, window) = open_view(test_cx, &data.host_data(), data.project(), SeatId::new());
        window.update(|window, _| window.remove_window());
        window.run_until_parked();
        assert!(view.read_with(window, |view, _| !view.loaded));
    }
}
