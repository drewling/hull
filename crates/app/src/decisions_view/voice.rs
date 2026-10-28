use std::ops::Range;
use std::time::{Duration, Instant};

use gpui::{AppContext, Context, div, prelude::*, px};
use gpui_component::{Disableable, IconName, Sizable, button::Button};
use hull_core::{
    DraftRevision, VoiceCancellation, VoiceSessionId, VoiceTarget, VoiceTargetId, VoiceUpdate,
};

use super::DecisionsView;
use crate::theme::{META_SIZE, Theme, spacing};

const MAX_RECORDING: Duration = Duration::from_secs(30);
const MONITOR_INTERVAL: Duration = Duration::from_millis(250);

#[derive(Clone, Copy, Debug, Default)]
pub(super) enum VoiceState {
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

pub(super) struct InboxVoice {
    pub(super) state: VoiceState,
    pub(super) target_id: VoiceTargetId,
    pub(super) revision: DraftRevision,
    context: Option<VoiceContext>,
}

impl Default for InboxVoice {
    fn default() -> Self {
        Self {
            state: VoiceState::Idle,
            target_id: VoiceTargetId::new(),
            revision: DraftRevision::new(0),
            context: None,
        }
    }
}

#[derive(Clone)]
pub(super) struct VoiceContext {
    attempt: VoiceTargetId,
    target: VoiceTarget,
    cancellation: VoiceCancellation,
    selection: Range<usize>,
    previous_text: String,
}

impl DecisionsView {
    pub(super) fn render_answer_voice_controls(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let can_record = self.state.can_answer() && self.editor_decision == self.state.selected;
        let mut controls = div().w_full().flex().items_center().gap(px(spacing::SM));
        match self.inbox_voice.state {
            VoiceState::Idle | VoiceState::Draft | VoiceState::Failed => {
                controls = controls.child(
                    Button::new("inbox-voice-record")
                        .icon(IconName::Mic)
                        .label(if matches!(self.inbox_voice.state, VoiceState::Failed) {
                            "Try again"
                        } else {
                            "Record"
                        })
                        .small()
                        .disabled(!can_record)
                        .on_click(cx.listener(|this, _, _, cx| this.record_answer(cx))),
                );
            }
            VoiceState::Starting => {
                controls = controls.child(
                    Button::new("inbox-voice-cancel-start")
                        .label("Cancel")
                        .small()
                        .on_click(cx.listener(|this, _, _, cx| this.cancel_answer_recording(cx))),
                );
            }
            VoiceState::Recording { started, .. } => {
                let seconds = started.elapsed().as_secs().min(MAX_RECORDING.as_secs());
                controls = controls
                    .child(
                        Button::new("inbox-voice-stop")
                            .label("Stop and transcribe")
                            .small()
                            .on_click(cx.listener(|this, _, _, cx| this.stop_answer_recording(cx))),
                    )
                    .child(
                        Button::new("inbox-voice-cancel")
                            .label("Cancel")
                            .small()
                            .on_click(
                                cx.listener(|this, _, _, cx| this.cancel_answer_recording(cx)),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(META_SIZE))
                            .text_color(theme.text_muted)
                            .child(format!("Recording · {seconds:02}s")),
                    );
            }
            VoiceState::CancellingStart => {
                controls = controls.child(
                    div()
                        .text_size(px(META_SIZE))
                        .text_color(theme.text_muted)
                        .child("Stopping microphone startup…"),
                );
            }
            VoiceState::Transcribing { .. } => {
                controls = controls
                    .child(
                        Button::new("inbox-voice-cancel-transcription")
                            .label("Cancel")
                            .small()
                            .on_click(
                                cx.listener(|this, _, _, cx| this.cancel_answer_recording(cx)),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(META_SIZE))
                            .text_color(theme.text_muted)
                            .child("Transcribing locally…"),
                    );
            }
        }
        controls
    }

    pub(super) fn record_answer(&mut self, cx: &mut Context<Self>) {
        if !matches!(
            self.inbox_voice.state,
            VoiceState::Idle | VoiceState::Draft | VoiceState::Failed
        ) {
            return;
        }
        let Some(snapshot) = self.state.selected() else {
            return;
        };
        if !self.state.can_answer() || self.editor_decision != Some(snapshot.request.id) {
            return;
        }
        let attempt = VoiceTargetId::new();
        let target = VoiceTarget::decision_answer(
            snapshot.request.scope.project(),
            None,
            None,
            self.inbox_voice.target_id,
            self.inbox_voice.revision,
            snapshot.request.id,
            snapshot.request.revision,
        );
        let cancellation = VoiceCancellation::new();
        let context = VoiceContext {
            attempt,
            target: target.clone(),
            cancellation: cancellation.clone(),
            selection: self.editor.read(cx).selected_range(),
            previous_text: self.editor.read(cx).value().to_string(),
        };
        self.inbox_voice.context = Some(context);
        self.inbox_voice.state = VoiceState::Starting;
        let data = self.data.clone();
        let window = self.window_handle;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = data.begin_voice_capture(target, cancellation).await;
            match result {
                Ok(session) => {
                    let accepted = this
                        .update(cx, |this, cx| {
                            let current = voice_start_attempt_is_current(
                                attempt,
                                this.inbox_voice
                                    .context
                                    .as_ref()
                                    .map(|context| context.attempt),
                                this.inbox_voice.state,
                            );
                            if !current {
                                return false;
                            }
                            this.inbox_voice.state = VoiceState::Recording {
                                session,
                                started: Instant::now(),
                            };
                            Self::monitor(attempt, session, window, cx);
                            cx.notify();
                            true
                        })
                        .unwrap_or(false);
                    if !accepted {
                        let _ = data.cancel_voice_capture(session).await;
                        let _ = this.update(cx, |this, cx| {
                            let cancelled = this.voice_attempt_matches(attempt)
                                && matches!(this.inbox_voice.state, VoiceState::CancellingStart);
                            if cancelled {
                                this.inbox_voice.context = None;
                                this.inbox_voice.state = VoiceState::Idle;
                                cx.notify();
                            }
                        });
                    }
                }
                Err(error) => {
                    let _ = this.update(cx, |this, cx| {
                        if this
                            .inbox_voice
                            .context
                            .as_ref()
                            .is_none_or(|context| context.attempt != attempt)
                        {
                            return;
                        }
                        if matches!(this.inbox_voice.state, VoiceState::CancellingStart) {
                            this.inbox_voice.context = None;
                            this.inbox_voice.state = VoiceState::Idle;
                        } else {
                            this.inbox_voice.context = None;
                            this.inbox_voice.state = VoiceState::Failed;
                            this.state.answer_status = Some(voice_error_message(&error));
                        }
                        cx.notify();
                    });
                }
            }
        })
        .detach();
    }

    fn monitor(
        attempt: VoiceTargetId,
        session: VoiceSessionId,
        window: gpui::AnyWindowHandle,
        cx: &mut Context<Self>,
    ) {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(MONITOR_INTERVAL).await;
                let keep_going = cx.update_window(window, |_, _, app| {
                    this.update(app, |this, app| {
                        let started = match this.inbox_voice.state {
                            VoiceState::Recording {
                                session: active,
                                started,
                            } if active == session && this.voice_attempt_matches(attempt) => {
                                started
                            }
                            _ => return false,
                        };
                        if started.elapsed() >= MAX_RECORDING {
                            this.stop_answer_recording(app);
                            return false;
                        }
                        app.notify();
                        true
                    })
                });
                if !matches!(keep_going, Ok(Ok(true))) {
                    break;
                }
            }
        })
        .detach();
    }

    pub(super) fn stop_answer_recording(&mut self, cx: &mut Context<Self>) {
        let VoiceState::Recording { session, .. } = self.inbox_voice.state else {
            return;
        };
        let Some(attempt) = self
            .inbox_voice
            .context
            .as_ref()
            .map(|context| context.attempt)
        else {
            return;
        };
        self.inbox_voice.state = VoiceState::Transcribing { session };
        let data = self.data.clone();
        let window = self.window_handle;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = data.stop_voice_capture(session).await;
            let _ = cx.update_window(window, |_, window, app| {
                let _ = this.update(app, |this, app| {
                    let Some(context) = this.inbox_voice.context.clone() else { return };
                    if !transcription_attempt_is_current(
                        attempt,
                        session,
                        context.attempt,
                        this.inbox_voice.state,
                    ) {
                        return;
                    }
                    let decision_pin = context.target.decision();
                    let current = this.state.can_answer()
                        && decision_pin.is_some_and(|(id, revision)| this.state.selected().is_some_and(|snapshot| {
                            snapshot.request.id == id && snapshot.request.revision == revision
                        }))
                        && this.editor_decision == decision_pin.map(|(id, _)| id)
                        && this.inbox_voice.target_id == context.target.target_id()
                        && this.inbox_voice.revision == context.target.draft_revision();
                    if !current {
                        this.inbox_voice.context = None;
                        this.inbox_voice.state = VoiceState::Failed;
                        this.state.answer_status = Some("The answer changed during recording. The transcript was not inserted. Record again.".to_owned());
                        app.notify();
                        return;
                    }
                    match result {
                        Ok(VoiceUpdate::Draft { target, text, .. }) if target == context.target => {
                            if let Some((replacement, cursor)) = replace_at_selection(
                                &context.previous_text,
                                context.selection,
                                text.as_str(),
                            ) {
                                this.inbox_voice.context = None;
                                this.inbox_voice.state = VoiceState::Draft;
                                this.state.draft.clone_from(&replacement);
                                this.state.answer_status = Some("Transcript added to the editable answer. Review it before answering.".to_owned());
                                this.editor.update(app, |editor, app| {
                                    editor.replace_all(replacement, window, app);
                                    editor.set_selected_range(cursor..cursor, app);
                                });
                            } else {
                                this.inbox_voice.context = None;
                                this.inbox_voice.state = VoiceState::Failed;
                                this.state.answer_status = Some("The answer selection changed. The transcript was not inserted.".to_owned());
                            }
                        }
                        Ok(_) => {
                            this.inbox_voice.context = None;
                            this.inbox_voice.state = VoiceState::Failed;
                            this.state.answer_status = Some("No transcript was produced. You can record again.".to_owned());
                        }
                        Err(error) => {
                            this.inbox_voice.context = None;
                            this.inbox_voice.state = VoiceState::Failed;
                            this.state.answer_status = Some(voice_error_message(&error));
                        }
                    }
                    app.notify();
                });
            });
        }).detach();
    }

    pub(super) fn cancel_answer_recording(&mut self, cx: &mut Context<Self>) {
        let Some(context) = self.inbox_voice.context.clone() else {
            return;
        };
        context.cancellation.cancel();
        let session = match self.inbox_voice.state {
            VoiceState::Recording { session, .. } | VoiceState::Transcribing { session } => {
                Some(session)
            }
            _ => None,
        };
        let wait_for_start = matches!(self.inbox_voice.state, VoiceState::Starting)
            && context.cancellation.capture_start_was_admitted();
        if wait_for_start {
            self.inbox_voice.state = VoiceState::CancellingStart;
        } else {
            self.inbox_voice.context = None;
            self.inbox_voice.state = VoiceState::Idle;
        }
        self.state.answer_status =
            Some("Recording cancelled. Your answer draft is unchanged.".to_owned());
        if let Some(session) = session {
            let data = self.data.clone();
            cx.spawn(async move |_, _| {
                let _ = data.cancel_voice_capture(session).await;
            })
            .detach();
        }
        cx.notify();
    }

    pub(super) fn invalidate_answer_voice(&mut self, cx: &mut Context<Self>) {
        if matches!(self.inbox_voice.state, VoiceState::CancellingStart) {
            self.advance_voice_revision();
            return;
        }
        if matches!(
            self.inbox_voice.state,
            VoiceState::Starting
                | VoiceState::CancellingStart
                | VoiceState::Recording { .. }
                | VoiceState::Transcribing { .. }
        ) {
            self.cancel_answer_recording(cx);
            if !matches!(self.inbox_voice.state, VoiceState::CancellingStart) {
                self.inbox_voice.state = VoiceState::Failed;
                self.state.answer_status = Some(
                    "Recording cancelled because the answer changed. Record again when ready."
                        .to_owned(),
                );
            }
        }
        self.advance_voice_revision();
    }

    fn advance_voice_revision(&mut self) {
        self.inbox_voice.revision = self.inbox_voice.revision.next().unwrap_or_else(|| {
            self.inbox_voice.target_id = VoiceTargetId::new();
            DraftRevision::new(0)
        });
    }

    fn voice_attempt_matches(&self, attempt: VoiceTargetId) -> bool {
        self.inbox_voice
            .context
            .as_ref()
            .is_some_and(|context| context.attempt == attempt)
    }
}

fn voice_start_attempt_is_current(
    attempt: VoiceTargetId,
    context_attempt: Option<VoiceTargetId>,
    state: VoiceState,
) -> bool {
    context_attempt == Some(attempt) && matches!(state, VoiceState::Starting)
}

fn transcription_attempt_is_current(
    completed_attempt: VoiceTargetId,
    completed_session: VoiceSessionId,
    current_attempt: VoiceTargetId,
    state: VoiceState,
) -> bool {
    completed_attempt == current_attempt
        && matches!(state, VoiceState::Transcribing { session } if session == completed_session)
}

fn replace_at_selection(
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

fn voice_error_message(error: &crate::shell::runtime_data::VoiceTaskError) -> String {
    use crate::shell::runtime_data::VoiceTaskError;
    match error {
        VoiceTaskError::Operation(hull_runtime::VoiceOperationError::ModelMissing) => "The local voice model is not installed. Install it before recording.".to_owned(),
        VoiceTaskError::Operation(hull_runtime::VoiceOperationError::MicrophoneUnavailable) => "Microphone access or the input device is unavailable. Check system permission and try again.".to_owned(),
        VoiceTaskError::Operation(hull_runtime::VoiceOperationError::Busy) => "Another voice session is already active. Cancel it before recording again.".to_owned(),
        _ => "Voice capture or local transcription failed. Your answer draft is unchanged.".to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::{
        VoiceState, replace_at_selection, transcription_attempt_is_current,
        voice_start_attempt_is_current,
    };
    use hull_core::VoiceSessionId;

    #[test]
    fn delayed_start_after_selection_change_cannot_adopt_the_new_attempt() {
        let old_attempt = hull_core::VoiceTargetId::new();
        let new_attempt = hull_core::VoiceTargetId::new();
        let state = VoiceState::Starting;

        assert!(!voice_start_attempt_is_current(
            old_attempt,
            Some(new_attempt),
            state,
        ));
        assert!(voice_start_attempt_is_current(
            new_attempt,
            Some(new_attempt),
            state,
        ));
    }

    #[test]
    fn delayed_transcription_after_cancel_and_restart_cannot_claim_new_session() {
        let cancelled_attempt = hull_core::VoiceTargetId::new();
        let restarted_attempt = hull_core::VoiceTargetId::new();
        let cancelled_session = VoiceSessionId::new();
        let restarted_session = VoiceSessionId::new();
        let restarted_state = VoiceState::Transcribing {
            session: restarted_session,
        };

        assert!(!transcription_attempt_is_current(
            cancelled_attempt,
            cancelled_session,
            restarted_attempt,
            restarted_state,
        ));
        assert!(transcription_attempt_is_current(
            restarted_attempt,
            restarted_session,
            restarted_attempt,
            restarted_state,
        ));
    }

    #[test]
    fn transcript_replaces_only_the_pinned_answer_selection() {
        assert_eq!(
            replace_at_selection("Plan old for Friday", 5..8, "new"),
            Some(("Plan new for Friday".to_owned(), 8))
        );
    }

    #[test]
    fn transcript_rejects_a_selection_inside_a_utf8_character() {
        assert_eq!(replace_at_selection("café", 3..4, "x"), None);
    }
}
