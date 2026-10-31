use crate::keymap::{self, ActionId, KeymapState};
use gpui::{Context, Window};

use super::NewWorkComposer;
#[cfg(target_os = "macos")]
use super::voice::VoiceState;
#[cfg(target_os = "macos")]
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

#[cfg(target_os = "macos")]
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
    #[cfg(target_os = "macos")]
    pub(crate) fn release_hold_to_talk(&mut self, cx: &mut Context<Self>) {
        let was_holding = self.dictate_key_phase == crate::voice_controls::DictateKeyPhase::Holding;
        self.dictate_key_phase = crate::voice_controls::DictateKeyPhase::Idle;
        self.dictate_key_generation = self.dictate_key_generation.wrapping_add(1);
        if was_holding {
            self.toggle_voice_capture(cx);
        }
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn handle_dictate_key_up(&mut self, cx: &mut Context<Self>) -> bool {
        if self.dictate_key_phase == crate::voice_controls::DictateKeyPhase::Pending {
            self.dictate_key_phase = crate::voice_controls::DictateKeyPhase::Idle;
            self.dictate_key_generation = self.dictate_key_generation.wrapping_add(1);
            self.toggle_voice_capture(cx);
            true
        } else if self.dictate_key_phase == crate::voice_controls::DictateKeyPhase::Holding {
            self.dictate_key_phase = crate::voice_controls::DictateKeyPhase::Idle;
            self.toggle_voice_capture(cx);
            true
        } else {
            false
        }
    }

    #[cfg(target_os = "macos")]
    pub(super) fn toggle_voice_capture(&mut self, cx: &mut Context<Self>) {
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
        let voice_active = voice_capture_active(self.voice_state);
        let dictate = cx
            .try_global::<KeymapState>()
            .is_some_and(|state| keymap::matches_state(event, ActionId::Dictate, state));
        if dictate {
            if event.is_held {
                window.prevent_default();
                cx.stop_propagation();
                return;
            }
            if cx
                .try_global::<crate::voice_preferences::VoicePreferences>()
                .is_none_or(|preferences| preferences.hold_to_talk)
            {
                self.dictate_key_phase = crate::voice_controls::DictateKeyPhase::Pending;
                self.dictate_key_generation = self.dictate_key_generation.wrapping_add(1);
                let generation = self.dictate_key_generation;
                cx.spawn(async move |this, cx| {
                    cx.background_executor()
                        .timer(crate::voice_controls::HOLD_TO_TALK_THRESHOLD)
                        .await;
                    let _ = this.update(cx, |this, cx| {
                        if this.dictate_key_phase == crate::voice_controls::DictateKeyPhase::Pending
                            && this.dictate_key_generation == generation
                        {
                            this.dictate_key_phase =
                                crate::voice_controls::DictateKeyPhase::Holding;
                            this.begin_voice_capture(cx);
                        }
                    });
                })
                .detach();
            } else {
                self.toggle_voice_capture(cx);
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
            if voice_active
                || self.dictate_key_phase == crate::voice_controls::DictateKeyPhase::Pending
            {
                if voice_active {
                    self.status.routine_notice = Some("Dictation discarded".to_owned());
                    self.cancel_voice_capture(cx);
                } else {
                    self.dictate_key_phase = crate::voice_controls::DictateKeyPhase::Idle;
                    self.dictate_key_generation = self.dictate_key_generation.wrapping_add(1);
                }
            } else {
                self.close(window, cx);
            }
            window.prevent_default();
            cx.stop_propagation();
        }
    }
}

#[cfg(all(test, target_os = "macos"))]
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
