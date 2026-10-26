use crate::keymap::{self, ActionId, KeymapState};
use gpui::{AppContext, Context, Window};

use super::{NewWorkComposer, SampleVoiceState, sample_voice_preview_enabled};

pub(super) fn matches_start_work_press_enter(
    secondary: bool,
    shift: bool,
    state: &KeymapState,
) -> bool {
    let Some(chord) = state.chord(ActionId::StartWork) else {
        return false;
    };
    let Ok(keystroke) = gpui::Keystroke::parse(chord) else {
        return false;
    };
    let modifiers = keystroke.modifiers;
    keystroke.key.eq_ignore_ascii_case("enter")
        && modifiers.secondary() == secondary
        && modifiers.shift == shift
        && !modifiers.control
        && !modifiers.alt
        && !modifiers.function
}

impl NewWorkComposer {
    fn handle_start_work_key_down(
        &mut self,
        event: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let matched = cx
            .try_global::<KeymapState>()
            .is_some_and(|state| keymap::matches_state(event, ActionId::StartWork, state));
        if matched {
            if !event.is_held {
                self.begin_submit(cx);
            }
            window.prevent_default();
            cx.stop_propagation();
        }
    }

    pub(super) fn handle_capture_key_down(
        &mut self,
        event: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let starts_work = cx
            .try_global::<KeymapState>()
            .is_some_and(|state| keymap::matches_state(event, ActionId::StartWork, state));
        if starts_work {
            self.handle_start_work_key_down(event, window, cx);
            return;
        }

        let key = event.keystroke.key.as_str();
        if key.eq_ignore_ascii_case("escape") {
            self.close(window, cx);
            window.prevent_default();
            cx.stop_propagation();
        }
    }

    pub(super) fn handle_key_down(
        &mut self,
        event: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !event.is_held
            && cx.try_global::<KeymapState>().is_some_and(|state| {
                sample_voice_preview_enabled()
                    && keymap::matches_state(event, ActionId::PreviewSampleVoiceDraft, state)
            })
        {
            self.toggle_sample_voice_draft(window.window_handle(), window, cx);
            window.prevent_default();
        }
    }

    fn insert_sample_voice_draft(&mut self, window: gpui::AnyWindowHandle, cx: &mut Context<Self>) {
        if !sample_voice_preview_enabled() {
            return;
        }
        let Some(project) = self.status.selected_project else {
            return;
        };
        if self.sample_voice == SampleVoiceState::Preparing {
            return;
        }
        let previous_text = self.editor.read(cx).value().to_string();
        self.sample_voice = SampleVoiceState::Preparing;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = crate::voice_draft::sample_voice_draft().await;
            let _ = cx.update_window(window, |_, window, app| {
                let _ = this.update(app, |this, app| {
                    if this.status.selected_project != Some(project) {
                        return;
                    }
                    this.sample_voice = SampleVoiceState::Idle;
                    if let Ok(text) = result {
                        this.editor.update(app, |editor, app| {
                            editor.set_value(text, window, app);
                        });
                        this.sample_voice = SampleVoiceState::Draft;
                        this.sample_voice_previous_text = Some(previous_text);
                        this.status.error = None;
                    } else {
                        this.status.error =
                            Some("The sample voice draft could not be prepared.".into());
                        this.submit_attempted = true;
                    }
                    app.notify();
                });
            });
        })
        .detach();
    }

    pub(super) fn toggle_sample_voice_draft(
        &mut self,
        handle: gpui::AnyWindowHandle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.sample_voice == SampleVoiceState::Draft {
            self.discard_sample_voice_draft(window, cx);
        } else {
            self.insert_sample_voice_draft(handle, cx);
        }
    }

    pub(crate) fn preview_sample_voice_from_palette(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.open {
            return;
        }
        self.toggle_sample_voice_draft(window.window_handle(), window, cx);
    }

    fn discard_sample_voice_draft(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.sample_voice != SampleVoiceState::Draft {
            return;
        }
        self.sample_voice = SampleVoiceState::Idle;
        let previous_text = self.sample_voice_previous_text.take().unwrap_or_default();
        self.editor.update(cx, |editor, cx| {
            editor.set_value(previous_text, window, cx);
        });
        cx.notify();
    }
}

#[cfg(test)]
pub(super) fn is_sample_voice_shortcut(platform_modifier: bool, shift: bool, key: &str) -> bool {
    sample_voice_preview_enabled() && platform_modifier && shift && key.eq_ignore_ascii_case("v")
}
