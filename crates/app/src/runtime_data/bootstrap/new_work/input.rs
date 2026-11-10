use crate::keymap::{self, ActionId, KeymapState};
use gpui::{Context, Window};

use super::NewWorkComposer;
#[cfg(target_os = "macos")]
use crate::voice_capture::VoiceHost;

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
    #[cfg(target_os = "macos")]
    pub(crate) fn handle_dictate_key_up(&mut self, key: &str, cx: &mut Context<Self>) -> bool {
        crate::voice_capture::is_dictate_key_release(key) && self.dictate_key_up(cx)
    }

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

    #[cfg(target_os = "macos")]
    pub(super) fn handle_capture_key_down(
        &mut self,
        event: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.dictate_key_down(event, window, cx) {
            return;
        }
        let voice_active = self.voice.state.is_active();
        let starts_work = cx
            .try_global::<KeymapState>()
            .is_some_and(|state| keymap::matches_state(event, ActionId::StartWork, state));
        if starts_work {
            if voice_active {
                window.prevent_default();
                cx.stop_propagation();
                return;
            }
            self.handle_start_work_key_down(event, window, cx);
            return;
        }

        let key = event.keystroke.key.as_str();
        if key.eq_ignore_ascii_case("escape") {
            match self.voice.state {
                crate::voice_capture::VoiceState::Recording { .. } => {
                    self.stop_voice_capture(cx);
                }
                crate::voice_capture::VoiceState::Starting => {
                    self.cancel_voice_capture(cx);
                }
                crate::voice_capture::VoiceState::CancellingStart
                | crate::voice_capture::VoiceState::Transcribing { .. } => {}
                _ => {
                    if !self.cancel_pending_hold() {
                        self.close(window, cx);
                    }
                }
            }
            window.prevent_default();
            cx.stop_propagation();
        }
    }
}
