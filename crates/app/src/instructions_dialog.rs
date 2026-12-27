//! The "Instructions…" dialog: a project's root instructions, which every seat reads on its next
//! run, or one seat's own role prompt.

use gpui::{
    App, AppContext as _, Context, Entity, IntoElement, ParentElement as _, Render, Styled as _,
    Task, Window, div, prelude::*, px,
};
use gpui_component::{Disableable as _, WindowExt as _, input::TextareaState};
use hull_core::{ContentHash, ProjectId, SeatId};
use std::path::PathBuf;

use crate::components::{
    ActionSize, ActionVariant, action_button, instructions_error, instructions_textarea,
};
use crate::dialogs::WindowDialogExt as _;
use crate::runtime_data::{RuntimeHostData, instructions::InstructionsError};
use crate::theme::{ActiveHullTheme as _, META_SIZE, spacing};

const PROJECT_EDITOR_HEIGHT: f32 = 160.0;
const SEAT_EDITOR_HEIGHT: f32 = 96.0;

#[derive(Clone, Copy)]
enum Subject {
    Project(ProjectId),
    Seat(ProjectId, SeatId),
}

struct Loaded {
    text: Option<String>,
    /// The project's instructions file and the revision a save expects.
    file: Option<(PathBuf, ContentHash)>,
}

pub(crate) struct InstructionsDialog {
    data: RuntimeHostData,
    subject: Subject,
    editor: Entity<TextareaState>,
    loaded: Option<Loaded>,
    saving: bool,
    error: Option<InstructionsError>,
    task: Option<Task<()>>,
}

impl InstructionsDialog {
    fn new(
        data: RuntimeHostData,
        subject: Subject,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut dialog = Self {
            data,
            subject,
            editor: cx.new(|cx| TextareaState::new(window, cx)),
            loaded: None,
            saving: false,
            error: None,
            task: None,
        };
        dialog.load(window, cx);
        dialog
    }

    /// Reads the saved text; a failed read leaves Retry beside the error.
    fn load(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.task.is_some() {
            return;
        }
        self.error = None;
        let (data, subject) = (self.data.clone(), self.subject);
        let handle = window.window_handle();
        self.task = Some(cx.spawn(async move |this, cx| {
            let result = match subject {
                Subject::Project(project) => {
                    data.project_instructions(project).await.map(|file| Loaded {
                        text: file.text,
                        file: Some((file.path, file.revision)),
                    })
                }
                Subject::Seat(project, seat) => data
                    .seat_role_prompt(project, seat)
                    .await
                    .map(|text| Loaded { text, file: None }),
            };
            cx.update_window(handle, |_, window, cx| {
                this.update(cx, |this, cx| {
                    this.task = None;
                    match result {
                        Ok(loaded) => {
                            let text = loaded.text.clone().unwrap_or_default();
                            this.loaded = Some(loaded);
                            this.editor.update(cx, |editor, cx| {
                                editor.set_value(text, window, cx);
                                editor.focus(window, cx);
                            });
                        }
                        Err(error) => this.error = Some(error),
                    }
                    cx.notify();
                })
                .ok();
            })
            .ok();
        }));
        cx.notify();
    }

    /// Saves `text` and closes. Blank text clears a seat's instructions; `overwrite` replaces a
    /// project file that changed since it was read.
    fn save(&mut self, text: String, overwrite: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.task.is_some() {
            return;
        }
        let Some(loaded) = &self.loaded else {
            return;
        };
        let revision = loaded.file.as_ref().map(|(_, revision)| revision.clone());
        let (data, subject) = (self.data.clone(), self.subject);
        let handle = window.window_handle();
        self.saving = true;
        self.error = None;
        self.task = Some(cx.spawn(async move |this, cx| {
            let result = async {
                match subject {
                    Subject::Project(project) => {
                        let revision = match revision {
                            Some(revision) if !overwrite => revision,
                            _ => data.project_instructions(project).await?.revision,
                        };
                        data.save_project_instructions(project, text, revision)
                            .await
                            .map(drop)
                    }
                    Subject::Seat(project, seat) => {
                        let prompt = Some(text).filter(|text| !text.trim().is_empty());
                        data.set_seat_role_prompt(project, seat, prompt).await
                    }
                }
            }
            .await;
            cx.update_window(handle, |_, window, cx| {
                this.update(cx, |this, cx| {
                    this.saving = false;
                    this.task = None;
                    match result {
                        Ok(()) => window.close_dialog(cx),
                        Err(error) => this.error = Some(error),
                    }
                    cx.notify();
                })
                .ok();
            })
            .ok();
        }));
        cx.notify();
    }

    fn error_message(&self, error: InstructionsError) -> &'static str {
        match (self.subject, error) {
            (Subject::Project(_), InstructionsError::Changed) => {
                "This file changed on disk. Reload or overwrite with this draft."
            }
            (Subject::Project(_), InstructionsError::TooLarge) => "Instructions are over 1 MiB.",
            (Subject::Project(_), InstructionsError::Failed) => {
                "Couldn’t read or save the project instructions."
            }
            (Subject::Seat(..), InstructionsError::TooLarge) => "Instructions are too long.",
            (Subject::Seat(..), _) if self.loaded.is_none() => {
                "Couldn’t read the seat’s instructions."
            }
            (Subject::Seat(..), _) => "Couldn’t save the seat’s instructions.",
        }
    }

    fn note(&self, text: String, cx: &App) -> gpui::Div {
        div()
            .text_size(px(META_SIZE))
            .text_color(cx.hull_theme().text_muted)
            .child(text)
    }
}

impl Render for InstructionsDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let project = matches!(self.subject, Subject::Project(_));
        let disabled = self.loaded.is_none() || self.task.is_some();
        let source = self
            .loaded
            .as_ref()
            .and_then(|loaded| loaded.file.as_ref())
            .map(|(path, _)| path.display().to_string());
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(if project { spacing::SM } else { spacing::XS }))
            .when(project, |body| {
                body.child(self.note(
                    source.map_or_else(
                        || "Root AGENTS.md will be created.".to_owned(),
                        |source| format!("Shared by every seat · {source}"),
                    ),
                    cx,
                ))
            })
            .child(instructions_textarea(
                &self.editor,
                if project {
                    "Project instructions"
                } else {
                    "Seat instructions"
                },
                disabled,
                if project {
                    PROJECT_EDITOR_HEIGHT
                } else {
                    SEAT_EDITOR_HEIGHT
                },
            ))
            .when(!project, |body| {
                body.child(self.note(
                    "Added to Hull’s instructions and the project’s AGENTS.md for this seat only."
                        .to_owned(),
                    cx,
                ))
            })
            .when_some(self.error, |body, error| {
                let reread = if self.loaded.is_none() {
                    Some(("retry-instructions", "Retry"))
                } else if error == InstructionsError::Changed {
                    Some(("reload-instructions", "Reload file"))
                } else {
                    None
                };
                let reread = reread.map(|(id, label)| {
                    action_button(id, ActionVariant::Default, ActionSize::Small)
                        .label(label)
                        .disabled(self.task.is_some())
                        .on_click(cx.listener(|this, _, window, cx| this.load(window, cx)))
                        .into_any_element()
                });
                body.child(instructions_error(
                    "instructions-dialog-error",
                    self.error_message(error),
                    reread,
                    cx,
                ))
            })
    }
}

pub(crate) fn open_project(
    data: RuntimeHostData,
    project: ProjectId,
    name: String,
    window: &mut Window,
    cx: &mut App,
) {
    open(data, Subject::Project(project), &name, window, cx);
}

/// Returns the dialog's view, which is released when the dialog closes.
pub(crate) fn open_seat(
    data: RuntimeHostData,
    (project, seat, name): (ProjectId, SeatId, &str),
    window: &mut Window,
    cx: &mut App,
) -> Entity<InstructionsDialog> {
    open(data, Subject::Seat(project, seat), name, window, cx)
}

fn open(
    data: RuntimeHostData,
    subject: Subject,
    name: &str,
    window: &mut Window,
    cx: &mut App,
) -> Entity<InstructionsDialog> {
    let view = cx.new(|cx| InstructionsDialog::new(data, subject, window, cx));
    let title = format!("{name} instructions");
    let opened = view.clone();
    window.open_owned_dialog(cx, move |dialog, _, app| {
        let state = view.read(app);
        let ready = state.loaded.is_some() && state.task.is_none();
        let saving = state.saving;
        let changed = state.error == Some(InstructionsError::Changed);
        let project = matches!(state.subject, Subject::Project(_));
        let creates = project
            && state
                .loaded
                .as_ref()
                .is_some_and(|loaded| loaded.text.is_none());
        let editor = state.editor.clone();
        let (save_view, clear_view) = (view.downgrade(), view.downgrade());
        let save = crate::components::DefaultAction::new(ready, move |window, app| {
            let text = editor.read(app).value().to_string();
            // The dialog may already be closed.
            save_view
                .update(app, |view, cx| view.save(text, changed, window, cx))
                .ok();
        });
        let footer = crate::components::dialog_footer(app)
            .when(!project, |footer| {
                footer.child(
                    action_button(
                        "clear-seat-instructions",
                        ActionVariant::Default,
                        ActionSize::Default,
                    )
                    .label("Clear")
                    .mr_auto()
                    .disabled(!ready)
                    .on_click(move |_, window, app| {
                        // The dialog may already be closed.
                        clear_view
                            .update(app, |view, cx| view.save(String::new(), false, window, cx))
                            .ok();
                    }),
                )
            })
            .child(crate::components::dialog_close_action("Cancel", saving))
            .child(save.button("save-instructions").label(if changed {
                "Overwrite"
            } else if creates {
                "Create AGENTS.md"
            } else {
                "Save"
            }));
        dialog
            .title(title.clone())
            .when(!project, |dialog| {
                dialog.gap(px(crate::components::DIALOG_CONTENT_GAP))
            })
            .width(px(crate::components::STANDARD_DIALOG_WIDTH))
            .overlay_closable(!saving)
            .keyboard(!saving)
            .close_button(false)
            .child(view.clone())
            .footer(footer)
            .on_ok(save.confirm())
    });
    opened
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    async fn closing_during_a_retry_drops_the_read(test_cx: &mut gpui::TestAppContext) {
        test_cx.executor().allow_parking();
        test_cx.update(crate::theme::init_test_app);
        let (_root, _runtime, _executor, data) =
            crate::runtime_data::test_support::routed_question_runtime_fixture();
        let (host, project) = (data.host_data(), data.project());
        let (view, window) = test_cx.add_window_view(move |window, cx| {
            InstructionsDialog::new(host, Subject::Seat(project, SeatId::new()), window, cx)
        });
        window.update(|window, _| window.remove_window());
        window.run_until_parked();
        assert!(view.read_with(window, |view, _| view.loaded.is_none()));
    }
}
