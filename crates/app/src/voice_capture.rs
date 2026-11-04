//! One voice capture flow for every composer that dictates: New Work, the seat composer and the
//! Inbox answer. A host keeps a [`VoiceCapture`] and implements [`VoiceHost`] for the few things
//! that differ (what the target is, where messages show, what happens when text is inserted).
//! Start, stop, cancel, the recording monitor and every stale-attempt guard live here once.

use std::{
    ops::Range,
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, Instant},
};

use gpui::{AnyWindowHandle, AppContext, Context, Entity, Window};
use gpui_component::input::TextareaState;
use hull_core::{VoiceCancellation, VoiceSessionId, VoiceTarget, VoiceUpdate};

use crate::{
    keymap::{self, ActionId, KeymapState},
    shell::runtime_data::{RuntimeProjectData, VoiceTaskError},
    voice_controls::{
        DictateKeyPhase, HOLD_TO_TALK_THRESHOLD, VOICE_CANCELING_STATUS, VoiceControlState,
        VoiceToggleAction, capture_fixture_active, voice_error_message, voice_toggle_action,
    },
};

pub(crate) fn hold_to_talk_enabled(cx: &gpui::App) -> bool {
    cx.try_global::<crate::voice_preferences::VoicePreferences>()
        .is_none_or(|preferences| preferences.hold_to_talk)
}

/// Keys whose release ends a Dictate shortcut hold.
pub(crate) fn is_dictate_key_release(key: &str) -> bool {
    matches!(
        key.to_ascii_lowercase().as_str(),
        "d" | "shift" | "cmd" | "meta" | "super"
    )
}

pub(crate) const MAX_RECORDING: Duration = hull_runtime::MAX_VOICE_RECORDING_DURATION;
pub(crate) const MONITOR_INTERVAL: Duration = Duration::from_millis(250);

/// Attempt ids are process-wide, so a reset host can never match a stale async completion.
fn next_attempt() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

#[derive(Clone, Copy, Debug, Default)]
pub(crate) enum VoiceState {
    #[default]
    Idle,
    Starting,
    CancellingStart,
    Recording {
        session: VoiceSessionId,
        started: Instant,
    },
    Transcribing {
        session: VoiceSessionId,
    },
    Draft,
    Failed,
}

impl VoiceState {
    pub(crate) const fn is_active(self) -> bool {
        matches!(
            self,
            Self::Starting
                | Self::CancellingStart
                | Self::Recording { .. }
                | Self::Transcribing { .. }
        )
    }

    pub(crate) const fn control_state(self) -> VoiceControlState {
        match self {
            Self::Idle => VoiceControlState::Ready,
            Self::Starting => VoiceControlState::Starting,
            Self::CancellingStart => VoiceControlState::Cancelling,
            Self::Recording { .. } => VoiceControlState::Recording,
            Self::Transcribing { .. } => VoiceControlState::Transcribing,
            Self::Draft => VoiceControlState::Draft,
            Self::Failed => VoiceControlState::Failed,
        }
    }

    /// Control state and status line for the four live states. Hosts own Idle, Draft and Failed.
    pub(crate) fn live_presentation(
        self,
        holding: bool,
    ) -> Option<(VoiceControlState, Option<String>)> {
        let status = match self {
            Self::Starting => "Preparing microphone…".to_owned(),
            Self::CancellingStart => VOICE_CANCELING_STATUS.to_owned(),
            Self::Recording { started, .. } if holding => {
                let seconds = started.elapsed().as_secs().min(MAX_RECORDING.as_secs());
                let remaining = MAX_RECORDING.as_secs().saturating_sub(seconds);
                if remaining <= 5 {
                    format!("Listening. {remaining}s left")
                } else {
                    "Listening. Release to insert.".to_owned()
                }
            }
            Self::Recording { .. } => "Listening. Click to stop.".to_owned(),
            Self::Transcribing { .. } => "Transcribing…".to_owned(),
            Self::Idle | Self::Draft | Self::Failed => return None,
        };
        Some((self.control_state(), Some(status)))
    }
}

#[derive(Clone)]
pub(crate) struct VoiceContext {
    pub(crate) attempt: u64,
    pub(crate) target: VoiceTarget,
    pub(crate) cancellation: VoiceCancellation,
    pub(crate) selection: Range<usize>,
    pub(crate) previous_text: String,
}

#[derive(Default)]
pub(crate) struct VoiceCapture {
    pub(crate) state: VoiceState,
    pub(crate) context: Option<VoiceContext>,
    /// The most recent attempt started by this host.
    pub(crate) attempt: u64,
    /// Text before the transcript was inserted, for Discard.
    pub(crate) previous_text: Option<String>,
    /// Text right after insertion, to tell whether the user has edited it since.
    pub(crate) inserted_text: Option<String>,
    pub(crate) draft_edited: bool,
    /// Hold-to-talk key or button phase. `hold_generation` invalidates the pending timer.
    pub(crate) hold: DictateKeyPhase,
    hold_generation: u64,
}

impl VoiceCapture {
    pub(crate) fn hold_pending(&self) -> bool {
        self.hold == DictateKeyPhase::Pending
    }

    pub(crate) fn hold_holding(&self) -> bool {
        self.hold == DictateKeyPhase::Holding
    }

    fn set_hold_idle(&mut self) {
        self.hold = DictateKeyPhase::Idle;
        self.hold_generation = self.hold_generation.wrapping_add(1);
    }

    fn is_current(&self, attempt: u64) -> bool {
        self.context
            .as_ref()
            .is_some_and(|context| context.attempt == attempt)
    }

    pub(crate) fn start_is_current(&self, attempt: u64) -> bool {
        self.is_current(attempt) && matches!(self.state, VoiceState::Starting)
    }

    pub(crate) fn transcription_is_current(&self, attempt: u64, session: VoiceSessionId) -> bool {
        self.is_current(attempt)
            && matches!(self.state, VoiceState::Transcribing { session: active } if active == session)
    }

    pub(crate) fn reset_draft(&mut self) {
        self.previous_text = None;
        self.inserted_text = None;
        self.draft_edited = false;
    }
}

pub(crate) fn replace_at_selection(
    previous: &str,
    selection: Range<usize>,
    transcript: &str,
) -> Option<(String, usize)> {
    if selection.start > selection.end
        || selection.end > previous.len()
        || !previous.is_char_boundary(selection.start)
        || !previous.is_char_boundary(selection.end)
    {
        return None;
    }
    let cursor = selection.start + transcript.len();
    let mut replacement = previous.to_owned();
    replacement.replace_range(selection, transcript);
    Some((replacement, cursor))
}

/// Discard restores the pre-dictation text only if the user has not touched the transcript.
pub(crate) fn voice_draft_restore_text(
    previous_text: &str,
    inserted_text: &str,
    current_text: &str,
    edited: bool,
) -> Option<String> {
    (!edited && current_text == inserted_text).then(|| previous_text.to_owned())
}

pub(crate) trait VoiceHost: Sized + 'static {
    /// What stays unchanged when voice fails, for example "typed text".
    const VOICE_DRAFT: &'static str;
    /// What the user is dictating into, for example "composer".
    const VOICE_NOUN: &'static str;

    fn voice(&self) -> &VoiceCapture;
    fn voice_mut(&mut self) -> &mut VoiceCapture;
    fn voice_data(&self) -> &RuntimeProjectData;
    fn voice_window(&self) -> AnyWindowHandle;
    fn voice_editor(&self) -> &Entity<TextareaState>;
    /// Host checks before recording. Returns the target to record for, or `None` to refuse.
    fn prepare_voice(&mut self, cx: &mut Context<Self>) -> Option<VoiceTarget>;
    /// Whether the host is still showing what the target was pinned to.
    fn voice_target_matches(&self, target: &VoiceTarget) -> bool;
    /// Shows or clears the host's voice error/status message.
    fn set_voice_message(&mut self, message: Option<String>);
    /// Called after a transcript was inserted into the editor as `text`.
    fn voice_inserted(&mut self, text: &str, reached_limit: bool, cx: &mut Context<Self>);

    /// Recording stopped, so any hold-to-talk phase ends.
    fn voice_stopped(&mut self) {
        self.voice_mut().hold = DictateKeyPhase::Idle;
    }
    fn voice_cancelled(&mut self) {
        self.set_voice_message(None);
    }
    fn voice_failed(&mut self, error: &VoiceTaskError, _cx: &mut Context<Self>) {
        self.set_voice_message(Some(voice_error_message(error, Self::VOICE_DRAFT)));
    }
    fn voice_control_state(&self) -> VoiceControlState {
        self.voice().state.control_state()
    }

    /// Starts the hold-to-talk timer. Recording begins if the key or button is still down after it.
    fn hold_press(&mut self, cx: &mut Context<Self>) {
        if !hold_to_talk_enabled(cx) || self.voice().hold != DictateKeyPhase::Idle {
            return;
        }
        let voice = self.voice_mut();
        voice.hold = DictateKeyPhase::Pending;
        voice.hold_generation = voice.hold_generation.wrapping_add(1);
        let generation = voice.hold_generation;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(HOLD_TO_TALK_THRESHOLD).await;
            let _ = this.update(cx, |this, cx| {
                let voice = this.voice_mut();
                if voice.hold == DictateKeyPhase::Pending && voice.hold_generation == generation {
                    voice.hold = DictateKeyPhase::Holding;
                    this.begin_voice_capture(cx);
                }
            });
        })
        .detach();
    }

    /// The Dictate key came up. A short press toggles and a long press stops. Returns whether it acted.
    fn dictate_key_up(&mut self, cx: &mut Context<Self>) -> bool {
        if self.voice().hold == DictateKeyPhase::Idle {
            return false;
        }
        self.voice_mut().set_hold_idle();
        self.toggle_voice_capture(cx);
        true
    }

    /// The mic button came up. A short press is a click, which records on its own.
    fn hold_button_release(&mut self, cx: &mut Context<Self>) {
        if self.voice().hold_pending() {
            self.voice_mut().set_hold_idle();
        } else if self.voice().hold_holding() {
            self.dictate_key_up(cx);
        }
    }

    /// The window lost focus: a held key will never report its release.
    fn release_hold_to_talk(&mut self, cx: &mut Context<Self>) {
        let was_holding = self.voice().hold_holding();
        self.voice_mut().set_hold_idle();
        if was_holding {
            self.toggle_voice_capture(cx);
        }
    }

    /// Handles the Dictate shortcut. Returns whether the event was the shortcut.
    fn dictate_key_down(
        &mut self,
        event: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let matched = cx
            .try_global::<KeymapState>()
            .is_some_and(|state| keymap::matches_state(event, ActionId::Dictate, state));
        if !matched {
            return false;
        }
        if !event.is_held {
            if hold_to_talk_enabled(cx) {
                self.hold_press(cx);
            } else {
                self.toggle_voice_capture(cx);
            }
        }
        window.prevent_default();
        cx.stop_propagation();
        true
    }

    /// Escape while the hold timer runs cancels it. Returns whether it did.
    fn cancel_pending_hold(&mut self) -> bool {
        let pending = self.voice().hold_pending();
        if pending {
            self.voice_mut().set_hold_idle();
        }
        pending
    }

    fn toggle_voice_capture(&mut self, cx: &mut Context<Self>) {
        match voice_toggle_action(self.voice_control_state()) {
            VoiceToggleAction::Start => self.begin_voice_capture(cx),
            VoiceToggleAction::Cancel => self.cancel_voice_capture(cx),
            VoiceToggleAction::Stop => self.stop_voice_capture(cx),
            VoiceToggleAction::Ignore => {}
        }
    }

    fn begin_voice_capture(&mut self, cx: &mut Context<Self>) {
        if !matches!(
            self.voice_control_state(),
            VoiceControlState::Ready | VoiceControlState::Failed
        ) {
            return;
        }
        let Some(target) = self.prepare_voice(cx) else {
            return;
        };
        let attempt = next_attempt();
        let cancellation = VoiceCancellation::new();
        let (selection, previous_text) = {
            let editor = self.voice_editor().read(cx);
            (editor.selected_range(), editor.value().to_string())
        };
        let voice = self.voice_mut();
        voice.attempt = attempt;
        voice.context = Some(VoiceContext {
            attempt,
            target: target.clone(),
            cancellation: cancellation.clone(),
            selection,
            previous_text,
        });
        voice.state = VoiceState::Starting;
        let data = self.voice_data().clone();
        let window = self.voice_window();
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = data
                .begin_voice_capture(target, cancellation, capture_fixture_active())
                .await;
            match result {
                Ok(session) => {
                    let accepted = this
                        .update(cx, |this, cx| {
                            this.accept_voice_start(attempt, session, window, cx)
                        })
                        .unwrap_or(false);
                    if !accepted {
                        let _ = data.cancel_voice_capture(session).await;
                        let _ = this.update(cx, |this, cx| {
                            this.finish_cancelled_voice_start(attempt, cx);
                        });
                    }
                }
                Err(error) => {
                    let _ = this.update(cx, |this, cx| {
                        this.finish_voice_start_error(attempt, &error, cx);
                    });
                }
            }
        })
        .detach();
    }

    fn accept_voice_start(
        &mut self,
        attempt: u64,
        session: VoiceSessionId,
        window: AnyWindowHandle,
        cx: &mut Context<Self>,
    ) -> bool {
        let voice = self.voice();
        let current = voice.start_is_current(attempt)
            && voice
                .context
                .as_ref()
                .is_some_and(|context| self.voice_target_matches(&context.target));
        if !current {
            return false;
        }
        self.voice_mut().state = VoiceState::Recording {
            session,
            started: Instant::now(),
        };
        Self::start_voice_monitor(attempt, session, window, cx);
        cx.notify();
        true
    }

    fn finish_cancelled_voice_start(&mut self, attempt: u64, cx: &mut Context<Self>) {
        let voice = self.voice_mut();
        if voice.is_current(attempt) && matches!(voice.state, VoiceState::CancellingStart) {
            voice.context = None;
            voice.state = VoiceState::Idle;
            cx.notify();
        }
    }

    fn finish_voice_start_error(
        &mut self,
        attempt: u64,
        error: &VoiceTaskError,
        cx: &mut Context<Self>,
    ) {
        if !self.voice().is_current(attempt) {
            return;
        }
        match self.voice().state {
            VoiceState::CancellingStart => self.finish_cancelled_voice_start(attempt, cx),
            VoiceState::Starting => {
                let simulated = error.is_simulated_preview();
                let voice = self.voice_mut();
                voice.context = None;
                voice.state = if simulated {
                    VoiceState::Idle
                } else {
                    VoiceState::Failed
                };
                if !simulated {
                    self.voice_failed(error, cx);
                }
            }
            _ => return,
        }
        cx.notify();
    }

    fn start_voice_monitor(
        attempt: u64,
        session: VoiceSessionId,
        window: AnyWindowHandle,
        cx: &mut Context<Self>,
    ) {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(MONITOR_INTERVAL).await;
                let keep_running = cx.update_window(window, |_, _, app| {
                    this.update(app, |this, app| {
                        let started = match this.voice().state {
                            VoiceState::Recording {
                                session: active,
                                started,
                            } if active == session && this.voice().is_current(attempt) => started,
                            _ => return false,
                        };
                        if started.elapsed() >= MAX_RECORDING {
                            this.stop_voice_capture(app);
                            return false;
                        }
                        app.notify();
                        true
                    })
                });
                if !matches!(keep_running, Ok(Ok(true))) {
                    break;
                }
            }
        })
        .detach();
    }

    fn stop_voice_capture(&mut self, cx: &mut Context<Self>) {
        let VoiceState::Recording { session, .. } = self.voice().state else {
            return;
        };
        let Some(attempt) = self.voice().context.as_ref().map(|context| context.attempt) else {
            return;
        };
        self.voice_stopped();
        self.voice_mut().state = VoiceState::Transcribing { session };
        let data = self.voice_data().clone();
        let window = self.voice_window();
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = data.stop_voice_capture(session).await;
            let _ = cx.update_window(window, |_, window, app| {
                let _ = this.update(app, |this, app| {
                    this.finish_transcription(attempt, session, result, window, app);
                });
            });
        })
        .detach();
    }

    fn fail_voice(&mut self, message: String) {
        let voice = self.voice_mut();
        voice.context = None;
        voice.state = VoiceState::Failed;
        self.set_voice_message(Some(message));
    }

    fn finish_transcription(
        &mut self,
        attempt: u64,
        session: VoiceSessionId,
        result: Result<VoiceUpdate, VoiceTaskError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(context) = self.voice().context.clone() else {
            return;
        };
        if !self.voice().transcription_is_current(attempt, session) {
            return;
        }
        let noun = Self::VOICE_NOUN;
        if !self.voice_target_matches(&context.target) {
            self.fail_voice(format!(
                "The {noun} changed during recording. The transcript was not inserted. Record again."
            ));
            cx.notify();
            return;
        }
        match result {
            Ok(VoiceUpdate::Draft {
                target,
                text,
                reached_duration_limit,
                ..
            }) if target == context.target => {
                if let Some((replacement, cursor)) = replace_at_selection(
                    &context.previous_text,
                    context.selection.clone(),
                    text.as_str(),
                ) {
                    let voice = self.voice_mut();
                    voice.context = None;
                    voice.state = VoiceState::Draft;
                    voice.previous_text = Some(context.previous_text);
                    voice.inserted_text = Some(replacement.clone());
                    voice.draft_edited = false;
                    self.set_voice_message(None);
                    self.voice_editor().update(cx, |editor, cx| {
                        editor.replace_all(replacement.clone(), window, cx);
                        editor.set_selected_range(cursor..cursor, cx);
                    });
                    self.voice_inserted(&replacement, reached_duration_limit, cx);
                } else {
                    self.fail_voice(format!(
                        "The {noun} selection changed. The transcript was not inserted. Record again."
                    ));
                }
            }
            Ok(_) => {
                self.fail_voice("No transcript was produced. You can record again.".to_owned());
            }
            Err(error) => {
                let voice = self.voice_mut();
                voice.context = None;
                voice.state = VoiceState::Failed;
                self.voice_failed(&error, cx);
            }
        }
        cx.notify();
    }

    /// Cancels whatever is in flight and returns to Idle. Also used when the target changes.
    fn cancel_voice_capture(&mut self, cx: &mut Context<Self>) {
        if matches!(self.voice().state, VoiceState::CancellingStart) {
            return;
        }
        let voice = self.voice();
        let start_admitted = voice.context.as_ref().is_some_and(|context| {
            context.cancellation.cancel();
            matches!(voice.state, VoiceState::Starting)
                && context.cancellation.capture_start_was_admitted()
        });
        if start_admitted {
            self.voice_mut().state = VoiceState::CancellingStart;
            self.voice_cancelled();
            cx.notify();
            return;
        }
        let voice = self.voice_mut();
        let session = match voice.state {
            VoiceState::Recording { session, .. } | VoiceState::Transcribing { session } => {
                Some(session)
            }
            _ => None,
        };
        voice.attempt = next_attempt();
        voice.state = VoiceState::Idle;
        voice.context = None;
        voice.reset_draft();
        self.voice_cancelled();
        if let Some(session) = session {
            let data = self.voice_data().clone();
            cx.spawn(async move |_, _| {
                let _ = data.cancel_voice_capture(session).await;
            })
            .detach();
        }
        cx.notify();
    }

    fn discard_voice_draft(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !matches!(self.voice().state, VoiceState::Draft) {
            return;
        }
        let current = self.voice_editor().read(cx).value().to_string();
        let voice = self.voice_mut();
        let previous = voice.previous_text.take();
        let restore = previous.and_then(|previous| {
            voice_draft_restore_text(
                &previous,
                voice.inserted_text.as_deref()?,
                &current,
                voice.draft_edited,
            )
        });
        voice.state = VoiceState::Idle;
        voice.reset_draft();
        if let Some(restore) = restore {
            self.voice_editor()
                .update(cx, |editor, cx| editor.replace_all(restore, window, cx));
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn context(attempt: u64) -> VoiceContext {
        VoiceContext {
            attempt,
            target: VoiceTarget::new_work(
                hull_core::ProjectId::new(),
                None,
                hull_core::VoiceTargetId::new(),
                hull_core::DraftRevision::new(0),
            ),
            cancellation: VoiceCancellation::new(),
            selection: 0..0,
            previous_text: String::new(),
        }
    }

    #[test]
    fn delayed_start_after_a_new_attempt_cannot_adopt_it() {
        let capture = VoiceCapture {
            state: VoiceState::Starting,
            context: Some(context(2)),
            ..VoiceCapture::default()
        };
        assert!(!capture.start_is_current(1));
        assert!(capture.start_is_current(2));
    }

    #[test]
    fn stale_transcription_cannot_clear_a_new_recording() {
        let session = VoiceSessionId::new();
        let recording = VoiceCapture {
            state: VoiceState::Recording {
                session,
                started: Instant::now(),
            },
            context: Some(context(2)),
            ..VoiceCapture::default()
        };
        assert!(!recording.transcription_is_current(1, session));
    }

    #[test]
    fn delayed_transcription_after_cancel_and_restart_cannot_claim_new_session() {
        let old_session = VoiceSessionId::new();
        let new_session = VoiceSessionId::new();
        let restarted = VoiceCapture {
            state: VoiceState::Transcribing {
                session: new_session,
            },
            context: Some(context(2)),
            ..VoiceCapture::default()
        };
        assert!(!restarted.transcription_is_current(1, old_session));
        assert!(!restarted.transcription_is_current(2, old_session));
        assert!(restarted.transcription_is_current(2, new_session));
    }

    #[test]
    fn active_voice_capture_blocks_start_work_submission() {
        let session = VoiceSessionId::new();
        for state in [
            VoiceState::Starting,
            VoiceState::CancellingStart,
            VoiceState::Recording {
                session,
                started: Instant::now(),
            },
            VoiceState::Transcribing { session },
        ] {
            assert!(state.is_active(), "{state:?}");
        }
        for state in [VoiceState::Idle, VoiceState::Draft, VoiceState::Failed] {
            assert!(!state.is_active(), "{state:?}");
        }
    }

    #[test]
    fn transcript_replaces_only_the_pinned_selection() {
        assert_eq!(
            replace_at_selection("one two three", 4..7, "2"),
            Some(("one 2 three".to_owned(), 5))
        );
    }

    #[test]
    fn transcript_rejects_a_selection_inside_a_utf8_character() {
        assert_eq!(replace_at_selection("é", 1..1, "x"), None);
    }

    #[test]
    fn discarding_an_edited_transcript_keeps_all_composer_text() {
        assert_eq!(
            voice_draft_restore_text("a", "a, spoken", "a, spoken and typed", true),
            None
        );
    }

    #[test]
    fn discarding_an_unchanged_transcript_restores_previous_text() {
        assert_eq!(
            voice_draft_restore_text("a", "a, spoken", "a, spoken", false),
            Some("a".to_owned())
        );
    }
}
