//! Dialog for the project-root instructions that every seat reads on its next run.

use crate::components::{
    ActionSize, ActionVariant, action_button, dialog_footer, instructions_error,
    instructions_textarea,
};
use crate::dialogs::WindowDialogExt as _;
use crate::runtime_data::{RuntimeHostData, instructions::InstructionsError};
use crate::theme::{ActiveHullTheme as _, META_SIZE, spacing};
use gpui::{
    App, Context, Entity, IntoElement, ParentElement as _, Render, Styled as _, Task, Window, div,
    prelude::*, px,
};
use gpui_component::{Disableable as _, WindowExt as _, input::TextareaState};
use hull_core::ProjectId;
use hull_runtime::ProjectInstructions;

const EDITOR_HEIGHT: f32 = 220.0;

struct ProjectInstructionsDialog {
    data: RuntimeHostData,
    project: ProjectId,
    editor: Entity<TextareaState>,
    loaded: Option<ProjectInstructions>,
    error: Option<InstructionsError>,
    busy: bool,
    task: Option<Task<()>>,
}

impl ProjectInstructionsDialog {
    fn load(&mut self, apply: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        let (data, project, handle) = (self.data.clone(), self.project, window.window_handle());
        self.task = Some(cx.spawn(async move |this, cx| {
            let result = data.project_instructions(project).await;
            cx.update_window(handle, |_, window, cx| {
                this.update(cx, |this, cx| {
                    this.busy = false;
                    this.task = None;
                    match result {
                        Ok(value) => {
                            this.loaded = Some(value);
                            this.error = None;
                            if apply {
                                let text = this
                                    .loaded
                                    .as_ref()
                                    .and_then(|value| value.text.as_deref())
                                    .unwrap_or_default();
                                this.editor
                                    .update(cx, |editor, cx| editor.set_value(text, window, cx));
                            }
                        }
                        Err(error) => this.error = Some(error),
                    }
                    cx.notify();
                })
                .ok()
            })
            .ok();
        }));
        cx.notify();
    }

    fn save(&mut self, overwrite: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(loaded) = self.loaded.clone() else {
            return;
        };
        self.busy = true;
        let text = self.editor.read(cx).value().to_string();
        let (data, project, handle) = (self.data.clone(), self.project, window.window_handle());
        self.task = Some(cx.spawn(async move |this, cx| {
            let result = async {
                let revision = if overwrite {
                    data.project_instructions(project).await?.revision
                } else {
                    loaded.revision
                };
                data.save_project_instructions(project, text, revision)
                    .await
            }
            .await;
            cx.update_window(handle, |_, window, cx| {
                this.update(cx, |this, cx| {
                    this.busy = false;
                    this.task = None;
                    match result {
                        Ok(_) => window.close_dialog(cx),
                        Err(error) => this.error = Some(error),
                    }
                    cx.notify();
                })
                .ok()
            })
            .ok();
        }));
        cx.notify();
    }
}

impl Render for ProjectInstructionsDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.hull_theme();
        let ready = self.loaded.is_some() && !self.busy;
        let changed = self.error == Some(InstructionsError::Changed);
        let source = self
            .loaded
            .as_ref()
            .map(|value| value.path.display().to_string())
            .unwrap_or_default();
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(spacing::SM))
            .child(
                div()
                    .text_size(px(META_SIZE))
                    .text_color(theme.text_muted)
                    .child(if source.is_empty() {
                        "Root AGENTS.md will be created.".to_owned()
                    } else {
                        format!("Shared by every seat · {source}")
                    }),
            )
            .child(instructions_textarea(
                &self.editor,
                "Project instructions",
                !ready,
                EDITOR_HEIGHT,
            ))
            .when_some(self.error, |body, error| {
                let text = match error {
                    InstructionsError::Changed => {
                        "This file changed on disk. Reload or overwrite with this draft."
                    }
                    InstructionsError::TooLarge => "Instructions are over 32 KB.",
                    InstructionsError::Failed => "Couldn’t read or save the project instructions.",
                };
                body.child(instructions_error(
                    "project-instructions-error",
                    text,
                    changed.then(|| {
                        action_button(
                            "reload-project-instructions",
                            ActionVariant::Default,
                            ActionSize::Small,
                        )
                        .label("Reload file")
                        .on_click(cx.listener(|this, _, window, cx| this.load(true, window, cx)))
                        .into_any_element()
                    }),
                    cx,
                ))
            })
    }
}

pub(super) fn open(
    data: RuntimeHostData,
    project: ProjectId,
    name: String,
    window: &mut Window,
    cx: &mut App,
) {
    let editor = cx.new(|cx| TextareaState::new(window, cx));
    let view = cx.new(|_| ProjectInstructionsDialog {
        data,
        project,
        editor,
        loaded: None,
        error: None,
        busy: false,
        task: None,
    });
    view.update(cx, |view, cx| view.load(true, window, cx));
    window.open_owned_dialog(cx, move |dialog, _, app| {
        let state = view.read(app);
        let ready = state.loaded.is_some() && !state.busy;
        let changed = state.error == Some(InstructionsError::Changed);
        let editor = state.editor.clone();
        let save_view = view.downgrade();
        let save = crate::components::DefaultAction::new(ready, move |window, app| {
            save_view
                .update(app, |view, cx| view.save(changed, window, cx))
                .ok();
        });
        dialog
            .title(format!("{name} instructions"))
            .width(px(crate::components::STANDARD_DIALOG_WIDTH))
            .overlay_closable(!state.busy)
            .keyboard(!state.busy)
            .close_button(false)
            .child(view.clone())
            .footer(
                dialog_footer(app)
                    .child(crate::components::dialog_close_action("Cancel", state.busy))
                    .child(
                        save.button("save-project-instructions").label(if changed {
                            "Overwrite"
                        } else if state
                            .loaded
                            .as_ref()
                            .is_some_and(|value| value.text.is_none())
                        {
                            "Create AGENTS.md"
                        } else {
                            "Save"
                        }),
                    ),
            )
            .on_ok(save.confirm())
    });
}
