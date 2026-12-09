//! The Instructions page: the text every seat starts with, saved as `AGENTS.md` in Hull's data folder.

use gpui::{
    Context, Entity, IntoElement, ParentElement as _, Render, Styled as _, Subscription, Task,
    Window, div, prelude::*, px,
};
use gpui_component::{
    Disableable as _,
    input::{InputEvent, Textarea, TextareaState},
};
use hull_runtime::HullInstructions;

use super::tools::tool_group;
use crate::components::{ActionSize, ActionVariant, action_button, settings_section};
use crate::runtime_data::{RuntimeHostData, instructions::InstructionsError};
use crate::theme::{ActiveHullTheme as _, BODY_SIZE, META_SIZE, spacing};

const EDITOR_HEIGHT: f32 = 150.0;

pub(super) struct InstructionsView {
    window: gpui::AnyWindowHandle,
    data: Option<RuntimeHostData>,
    editor: Entity<TextareaState>,
    loaded: Option<HullInstructions>,
    error: Option<InstructionsError>,
    busy: bool,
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
            let result = data.hull_instructions().await;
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
            let result = data.save_hull_instructions(text, revision).await;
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
        result: Result<HullInstructions, InstructionsError>,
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

    fn saved_text(&self) -> &str {
        self.loaded
            .as_ref()
            .and_then(|loaded| loaded.text.as_deref())
            .unwrap_or_default()
    }
}

impl Render for InstructionsView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.hull_theme();
        let ready = self.data.is_some() && self.loaded.is_some();
        let unchanged = self.editor.read(cx).value().as_ref() == self.saved_text();
        let message = self.error.map(|error| match error {
            InstructionsError::Changed => {
                "These instructions changed elsewhere. Reload to see them."
            }
            InstructionsError::TooLarge => "Instructions are over 32 KB.",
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
                .gap(px(spacing::LG))
                .child(
                    div()
                        .w_full()
                        // Textarea binds Tab to indent; in Settings Tab moves focus instead.
                        .capture_action(|_: &gpui_component::input::IndentInline, window, cx| {
                            window.focus_next(cx);
                            window.prevent_default();
                            cx.stop_propagation();
                        })
                        .capture_action(|_: &gpui_component::input::OutdentInline, window, cx| {
                            window.focus_prev(cx);
                            window.prevent_default();
                            cx.stop_propagation();
                        })
                        .child(
                            Textarea::new(&self.editor)
                                .aria_label("Hull instructions")
                                .text_size(px(BODY_SIZE))
                                .disabled(!ready || self.busy)
                                .w_full()
                                .h(px(EDITOR_HEIGHT)),
                        ),
                )
                .when_some(message, |body, message| {
                    body.child(
                        div()
                            .id("instructions-error")
                            .role(gpui::Role::Status)
                            .aria_label(message)
                            .flex()
                            .items_center()
                            .gap(px(spacing::SM))
                            .text_size(px(META_SIZE))
                            .text_color(theme.status_error)
                            .child(message)
                            .when(can_reload, |row| {
                                row.child(
                                    action_button(
                                        "reload-instructions",
                                        ActionVariant::Default,
                                        ActionSize::Small,
                                    )
                                    .label("Reload")
                                    .disabled(self.busy)
                                    .on_click(cx.listener(|this, _, _, cx| this.reload(cx))),
                                )
                            }),
                    )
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
                            .label("Use default")
                            .min_w(px(96.))
                            .text_size(px(BODY_SIZE))
                            .disabled(!ready || self.busy)
                            .on_click(cx.listener(|this, _, _, cx| this.save(String::new(), cx))),
                        )
                        .child(
                            action_button(
                                "save-instructions",
                                ActionVariant::Primary,
                                ActionSize::Default,
                            )
                            .label("Save")
                            .min_w(px(55.))
                            .text_size(px(BODY_SIZE))
                            .disabled(!ready || self.busy || unchanged)
                            .on_click(cx.listener(|this, _, _, cx| {
                                let text = this.editor.read(cx).value().to_string();
                                this.save(text, cx);
                            })),
                        ),
                )
                .child(tool_group(
                    "Also included",
                    vec![
                        ("Hull’s built-in prompt".to_owned(), "Always included."),
                        (
                            "Project instructions".to_owned(),
                            "AGENTS.md and CLAUDE.md in each project folder",
                        ),
                    ],
                    cx,
                ))
                .into_any_element()
        };
        settings_section(
            "Instructions",
            "Every seat starts with these. Saved as AGENTS.md in Hull’s data folder.",
            None,
            body,
            cx,
        )
    }
}

#[cfg(test)]
mod tests {
    use crate::settings_view::{SettingsPage, SettingsView};

    #[gpui::test]
    async fn save_and_use_default_change_the_saved_instructions(
        test_cx: &mut gpui::TestAppContext,
    ) {
        test_cx.executor().allow_parking();
        test_cx.update(crate::theme::init_test_app);
        let (_root, runtime, executor, data) =
            crate::runtime_data::test_support::routed_question_runtime_fixture();
        let (settings, window) = test_cx.add_window_view(|window, cx| {
            let mut view = SettingsView::new(window, cx);
            view.page = SettingsPage::Instructions;
            view.set_runtime_state(Some(data.host_data()), false, cx);
            view
        });
        let view = window.update(|_, cx| settings.read(cx).instructions.clone());
        window
            .condition(&view, |view, _| view.loaded.is_some() && !view.busy)
            .await;
        assert_eq!(
            executor.block_on(runtime.hull_instructions()).unwrap().text,
            None
        );

        window.update(|window, cx| {
            view.update(cx, |view, cx| {
                view.editor
                    .update(cx, |editor, cx| editor.set_value("Be brief.", window, cx));
                view.save("Be brief.".to_owned(), cx);
            });
        });
        window
            .condition(&view, |view, _| {
                !view.busy && view.saved_text() == "Be brief."
            })
            .await;
        assert_eq!(
            executor
                .block_on(runtime.hull_instructions())
                .unwrap()
                .text
                .as_deref(),
            Some("Be brief.")
        );

        window.update(|_, cx| view.update(cx, |view, cx| view.save(String::new(), cx)));
        window
            .condition(&view, |view, cx| {
                !view.busy
                    && view.saved_text().is_empty()
                    && view.editor.read(cx).value().is_empty()
            })
            .await;
        assert_eq!(
            executor.block_on(runtime.hull_instructions()).unwrap().text,
            None
        );
    }
}
