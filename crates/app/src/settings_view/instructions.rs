//! The Instructions page: the text every seat starts with, saved as `AGENTS.md` in Hull's data folder.

use gpui::{
    Context, Entity, IntoElement, ParentElement as _, Render, Styled as _, Subscription, Task,
    Window, div, prelude::*, px,
};
use gpui_component::{
    Disableable as _,
    input::{InputEvent, TextareaState},
};
use hull_runtime::{Prompt, PromptId};

use crate::components::{
    ActionSize, ActionVariant, action_button, instructions_error, instructions_textarea,
    settings_page,
};
use crate::runtime_data::{RuntimeHostData, instructions::InstructionsError};
use crate::theme::{ActiveHullTheme as _, META_SIZE, spacing};

const EDITOR_MIN_HEIGHT: f32 = 150.0;
/// The window height the editor leaves to the titlebar, page header and the rows under it.
const EDITOR_PAGE_CHROME: f32 = 280.0;

pub(super) struct InstructionsView {
    window: gpui::AnyWindowHandle,
    data: Option<RuntimeHostData>,
    editor: Entity<TextareaState>,
    loaded: Option<Prompt>,
    error: Option<InstructionsError>,
    busy: bool,
    /// What "Reset to default" removed, offered back until the empty editor changes.
    reset: Option<String>,
    task: Option<Task<()>>,
    _editor_events: Subscription,
}

impl InstructionsView {
    pub(super) fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let editor = cx.new(|cx| TextareaState::new(window, cx));
        let events = cx.subscribe(&editor, |this, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                if this.loaded.is_some()
                    && matches!(
                        this.error,
                        Some(InstructionsError::TooLarge | InstructionsError::Failed)
                    )
                {
                    this.error = None;
                }
                cx.notify();
            }
        });
        Self {
            window: window.window_handle(),
            data: None,
            editor,
            loaded: None,
            error: None,
            busy: false,
            reset: None,
            task: None,
            _editor_events: events,
        }
    }

    pub(super) fn set_data(&mut self, data: Option<RuntimeHostData>, cx: &mut Context<Self>) {
        let same_host = self
            .data
            .as_ref()
            .zip(data.as_ref())
            .is_some_and(|(current, next)| current.same_host(next));
        if same_host {
            return;
        }
        self.data = data;
        self.loaded = None;
        self.error = None;
        self.reset = None;
        self.reload(cx);
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        self.task = None;
        self.error = None;
        let Some(data) = self.data.clone() else {
            self.busy = false;
            cx.notify();
            return;
        };
        self.busy = true;
        let handle = self.window;
        self.task = Some(cx.spawn(async move |this, cx| {
            let result = data.prompts().await.and_then(|prompts| {
                prompts
                    .into_iter()
                    .find(|prompt| prompt.id == PromptId::Instructions)
                    .ok_or(InstructionsError::Failed)
            });
            cx.update_window(handle, |_, window, cx| {
                this.update(cx, |this, cx| this.finish(result, true, window, cx))
                    .ok();
            })
            .ok();
        }));
        cx.notify();
    }

    /// Saves `text`; blank text removes the saved instructions so the default applies.
    fn save(&mut self, text: String, cx: &mut Context<Self>) {
        let (Some(data), Some(loaded)) = (self.data.clone(), &self.loaded) else {
            return;
        };
        let blank = text.trim().is_empty();
        let revision = loaded.revision.clone();
        self.busy = true;
        self.error = None;
        let handle = self.window;
        self.task = Some(cx.spawn(async move |this, cx| {
            let result = data
                .save_prompt(PromptId::Instructions, text, revision)
                .await;
            cx.update_window(handle, |_, window, cx| {
                this.update(cx, |this, cx| this.finish(result, blank, window, cx))
                    .ok();
            })
            .ok();
        }));
        cx.notify();
    }

    fn finish(
        &mut self,
        result: Result<Prompt, InstructionsError>,
        apply: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.busy = false;
        self.task = None;
        match result {
            Ok(instructions) => {
                self.loaded = Some(instructions);
                if apply {
                    let text = self.saved_text().to_owned();
                    self.editor
                        .update(cx, |editor, cx| editor.set_value(text, window, cx));
                }
            }
            Err(error) => self.error = Some(error),
        }
        cx.notify();
    }

    fn reset_or_undo(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(previous) = self
            .reset
            .take()
            .filter(|_| self.saved_text().is_empty() && self.editor.read(cx).value().is_empty())
        {
            self.editor.update(cx, |editor, cx| {
                editor.set_value(previous.clone(), window, cx)
            });
            self.save(previous, cx);
        } else {
            let current = self.editor.read(cx).value().to_string();
            self.reset = (!current.trim().is_empty()).then_some(current);
            self.save(String::new(), cx);
        }
    }

    fn saved_text(&self) -> &str {
        self.loaded
            .as_ref()
            .and_then(|loaded| loaded.edited.as_deref())
            .unwrap_or_default()
    }
}

impl Render for InstructionsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.hull_theme();
        let ready = self.data.is_some() && self.loaded.is_some();
        let unchanged = self.editor.read(cx).value().as_ref() == self.saved_text();
        let can_undo = self.reset.is_some() && unchanged && self.saved_text().is_empty();
        let height =
            (f32::from(window.viewport_size().height) - EDITOR_PAGE_CHROME).max(EDITOR_MIN_HEIGHT);
        let message = self.error.map(|error| match error {
            InstructionsError::Changed => {
                "These instructions changed elsewhere. Reload to see them."
            }
            InstructionsError::TooLarge => "Instructions are over 1 MiB.",
            InstructionsError::Failed if self.loaded.is_none() => "Couldn’t read the instructions.",
            InstructionsError::Failed => "Couldn’t save the instructions.",
        });
        let can_reload = self.data.is_some()
            && (self.loaded.is_none() || self.error == Some(InstructionsError::Changed));
        let body = if self.data.is_none() {
            div()
                .text_color(theme.text_muted)
                .child("Connect Hull to edit its instructions.")
                .into_any_element()
        } else {
            div()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(spacing::MD))
                .child(instructions_textarea(
                    &self.editor,
                    "Hull instructions",
                    !ready || self.busy,
                    height,
                ))
                .when_some(message, |body, message| {
                    let reload = can_reload.then(|| {
                        action_button(
                            "reload-instructions",
                            ActionVariant::Default,
                            ActionSize::Default,
                        )
                        .label("Reload")
                        .disabled(self.busy)
                        .on_click(cx.listener(|this, _, _, cx| this.reload(cx)))
                        .into_any_element()
                    });
                    body.child(instructions_error(
                        "instructions-error",
                        message,
                        reload,
                        cx,
                    ))
                })
                .child(
                    div()
                        .flex()
                        .justify_end()
                        .gap(px(spacing::XS))
                        .child(
                            action_button(
                                "use-default-instructions",
                                ActionVariant::Default,
                                ActionSize::Default,
                            )
                            .label(if can_undo {
                                "Undo reset"
                            } else {
                                "Reset to default"
                            })
                            .disabled(!ready || self.busy)
                            .on_click(
                                cx.listener(|this, _, window, cx| this.reset_or_undo(window, cx)),
                            ),
                        )
                        .children((ready && !unchanged).then(|| {
                            action_button(
                                "save-instructions",
                                ActionVariant::Primary,
                                ActionSize::Default,
                            )
                            .label("Save")
                            .disabled(self.busy)
                            .on_click(cx.listener(
                                |this, _, window, cx| {
                                    // Save goes once nothing is left to save; typing carries on.
                                    this.editor
                                        .update(cx, |editor, cx| editor.focus(window, cx));
                                    let text = this.editor.read(cx).value().to_string();
                                    this.save(text, cx);
                                },
                            ))
                        })),
                )
                .child(
                    div()
                        .text_size(px(META_SIZE))
                        .text_color(theme.text_muted)
                        .child("Also included: AGENTS.md and CLAUDE.md in each project folder. Add another file with @ and its path, such as @~/.claude/CLAUDE.md."),
                )
                .into_any_element()
        };
        settings_page("Instructions", "Every seat starts with these.", None, cx).child(body)
    }
}
