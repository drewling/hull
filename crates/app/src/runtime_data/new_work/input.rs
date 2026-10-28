use crate::keymap::{self, ActionId, KeymapState};
use gpui::{Context, Window};

use super::{NewWorkComposer, voice::VoiceState};
use crate::voice_controls::{VoiceControlState, VoiceToggleAction, voice_toggle_action};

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

pub(super) fn voice_capture_active(state: VoiceState) -> bool {
    matches!(
        state,
        VoiceState::Starting
            | VoiceState::CancellingStart
            | VoiceState::Recording { .. }
            | VoiceState::Transcribing { .. }
    )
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
        let voice_active = voice_capture_active(self.voice_state);
        let dictate = cx
            .try_global::<KeymapState>()
            .is_some_and(|state| keymap::matches_state(event, ActionId::Dictate, state));
        if dictate {
            if !event.is_held {
                let control_state = match self.voice_state {
                    VoiceState::Idle => VoiceControlState::Ready,
                    VoiceState::Starting => VoiceControlState::Starting,
                    VoiceState::CancellingStart => VoiceControlState::Cancelling,
                    VoiceState::Recording { .. } => VoiceControlState::Recording,
                    VoiceState::Transcribing { .. } => VoiceControlState::Transcribing,
                    VoiceState::Draft => VoiceControlState::Draft,
                    VoiceState::Failed => VoiceControlState::Failed,
                };
                match voice_toggle_action(control_state) {
                    VoiceToggleAction::Start => self.begin_voice_capture(cx),
                    VoiceToggleAction::Cancel => self.cancel_voice_capture(cx),
                    VoiceToggleAction::Stop => self.stop_voice_capture(cx),
                    VoiceToggleAction::Ignore => {}
                }
            }
            window.prevent_default();
            cx.stop_propagation();
            return;
        }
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
            if voice_active {
                self.cancel_voice_capture(cx);
            } else {
                self.close(window, cx);
            }
            window.prevent_default();
            cx.stop_propagation();
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use hull_core::VoiceSessionId;

    use super::*;

    #[test]
    fn active_voice_capture_blocks_start_work_submission() {
        for state in [
            VoiceState::Starting,
            VoiceState::CancellingStart,
            VoiceState::Recording {
                session: VoiceSessionId::new(),
                started: Instant::now(),
            },
            VoiceState::Transcribing {
                session: VoiceSessionId::new(),
            },
        ] {
            assert!(voice_capture_active(state), "{state:?}");
        }
        for state in [VoiceState::Idle, VoiceState::Draft, VoiceState::Failed] {
            assert!(!voice_capture_active(state), "{state:?}");
        }
    }
}
