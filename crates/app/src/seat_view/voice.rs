use std::{
    ops::Range,
    time::{Duration, Instant},
};

use gpui::{AnyWindowHandle, AppContext, Context, Window};
use hull_core::{DraftRevision, VoiceCancellation, VoiceSessionId, VoiceTarget, VoiceUpdate};

use super::SeatView;
use crate::{shell::runtime_data::VoiceTaskError, voice_controls::VoiceControlState};

const MAX_RECORDING: Duration = hull_runtime::MAX_VOICE_RECORDING_DURATION;
const MONITOR_INTERVAL: Duration = Duration::from_millis(250);
const MODEL_AVAILABILITY_POLL_INTERVAL: Duration = Duration::from_secs(2);
pub(super) const MODEL_MISSING_MESSAGE: &str = crate::voice_controls::MODEL_MISSING_MESSAGE;
pub(super) const MODEL_MISSING_TOOLTIP: &str = crate::voice_controls::MODEL_MISSING_TOOLTIP;

#[derive(Clone, Copy, Debug)]
pub(super) enum SeatVoiceState {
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

impl SeatVoiceState {
    pub(super) fn is_active(self) -> bool {
        matches!(
            self,
            Self::Starting
                | Self::CancellingStart
                | Self::Recording { .. }
                | Self::Transcribing { .. }
        )
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) enum VoiceModelAvailability {
    #[default]
    Available,
    Missing,
}

impl VoiceModelAvailability {
    pub(super) const fn is_missing(self) -> bool {
        matches!(self, Self::Missing)
    }
}

#[derive(Clone)]
pub(super) struct SeatVoiceContext {
    attempt: u64,
    target: VoiceTarget,
    cancellation: VoiceCancellation,
    selection: Range<usize>,
    previous_text: String,
}

impl SeatView {
    pub(super) fn toggle_voice_capture(&mut self, cx: &mut Context<Self>) {
        let control_state = match self.voice_state {
            SeatVoiceState::Idle => VoiceControlState::Ready,
            SeatVoiceState::Starting => VoiceControlState::Starting,
            SeatVoiceState::CancellingStart => VoiceControlState::Cancelling,
            SeatVoiceState::Recording { .. } => VoiceControlState::Recording,
            SeatVoiceState::Transcribing { .. } => VoiceControlState::Transcribing,
            SeatVoiceState::Draft => VoiceControlState::Draft,
            SeatVoiceState::Failed => VoiceControlState::Failed,
        };
        match crate::voice_controls::voice_toggle_action(control_state) {
            crate::voice_controls::VoiceToggleAction::Start => self.begin_voice_capture(cx),
            crate::voice_controls::VoiceToggleAction::Cancel => self.cancel_voice_capture(cx),
            crate::voice_controls::VoiceToggleAction::Stop => self.stop_voice_capture(cx),
            crate::voice_controls::VoiceToggleAction::Ignore => {}
        }
    }

    pub(super) fn voice_presentation(
        &self,
        cx: &Context<Self>,
    ) -> (VoiceControlState, Option<String>) {
        match self.voice_state {
            SeatVoiceState::Idle => (VoiceControlState::Ready, None),
            SeatVoiceState::Starting => (
                VoiceControlState::Starting,
                Some("Preparing microphone…".to_owned()),
            ),
            SeatVoiceState::CancellingStart => (
                VoiceControlState::Cancelling,
                Some(crate::voice_controls::VOICE_CANCELING_STATUS.to_owned()),
            ),
            SeatVoiceState::Recording { started, .. } => {
                let seconds = started.elapsed().as_secs().min(MAX_RECORDING.as_secs());
                let status =
                    if self.dictate_key_phase == crate::voice_controls::DictateKeyPhase::Holding {
                        let remaining = MAX_RECORDING.as_secs().saturating_sub(seconds);
                        if remaining <= 5 {
                            format!("Listening. {remaining}s left")
                        } else {
                            "Listening. Release to insert.".to_owned()
                        }
                    } else {
                        "Listening. Click to stop.".to_owned()
                    };
                (VoiceControlState::Recording, Some(status))
            }
            SeatVoiceState::Transcribing { .. } => (
                VoiceControlState::Transcribing,
                Some("Transcribing…".to_owned()),
            ),
            SeatVoiceState::Draft => {
                let edited = self
                    .voice_inserted_text
                    .as_ref()
                    .is_some_and(|inserted| self.editor.read(cx).value().as_str() != inserted);
                (
                    if edited {
                        VoiceControlState::DraftEdited
                    } else {
                        VoiceControlState::Draft
                    },
                    Some(if edited {
                        "Edited transcript text will be kept. Send remains a separate action."
                            .to_owned()
                    } else {
                        "Voice draft · editable. Send remains a separate action.".to_owned()
                    }),
                )
            }
            SeatVoiceState::Failed => (VoiceControlState::Failed, None),
        }
    }

    pub(super) fn begin_voice_capture(&mut self, cx: &mut Context<Self>) {
        if !crate::voice_controls::voice_record_enabled(self.voice_model_availability.is_missing())
        {
            self.composer_error = Some(MODEL_MISSING_MESSAGE.to_owned());
            cx.notify();
            return;
        }
        if !matches!(
            self.voice_state,
            SeatVoiceState::Idle | SeatVoiceState::Failed
        ) {
            return;
        }
        self.composer_notice = None;
        self.voice_attempt = self.voice_attempt.wrapping_add(1);
        let attempt = self.voice_attempt;
        let target = VoiceTarget::composer(
            self.target.project,
            self.target.seat,
            None,
            self.voice_target_id,
            DraftRevision::new(self.voice_revision),
        );
        let cancellation = VoiceCancellation::new();
        let context = SeatVoiceContext {
            attempt,
            target: target.clone(),
            cancellation: cancellation.clone(),
            selection: self.editor.read(cx).selected_range(),
            previous_text: self.editor.read(cx).value().to_string(),
        };
        self.voice_context = Some(context);
        self.voice_state = SeatVoiceState::Starting;
        let data = self.data.clone();
        let window = self.window_handle;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = data
                .begin_voice_capture(
                    target,
                    cancellation,
                    crate::voice_controls::capture_fixture_active(),
                )
                .await;
            match result {
                Ok(session) => {
                    let accepted = this
                        .update(cx, |this, cx| {
                            this.accept_voice_capture_start(attempt, session, window, cx)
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
                        this.finish_voice_capture_start_error(attempt, &error, cx);
                    });
                }
            }
        })
        .detach();
    }

    fn accept_voice_capture_start(
        &mut self,
        attempt: u64,
        session: VoiceSessionId,
        window: AnyWindowHandle,
        cx: &mut Context<Self>,
    ) -> bool {
        let current = self.voice_context.as_ref().is_some_and(|context| {
            context.attempt == attempt
                && matches!(self.voice_state, SeatVoiceState::Starting)
                && context.target.project() == self.target.project
                && context.target.seat() == Some(self.target.seat)
                && context.target.target_id() == self.voice_target_id
                && context.target.draft_revision() == DraftRevision::new(self.voice_revision)
        });
        if !current {
            return false;
        }
        self.voice_state = SeatVoiceState::Recording {
            session,
            started: Instant::now(),
        };
        Self::start_voice_monitor(attempt, session, window, cx);
        cx.notify();
        true
    }

    fn finish_voice_capture_start_error(
        &mut self,
        attempt: u64,
        error: &VoiceTaskError,
        cx: &mut Context<Self>,
    ) {
        if self
            .voice_context
            .as_ref()
            .is_none_or(|context| context.attempt != attempt)
        {
            return;
        }
        if matches!(self.voice_state, SeatVoiceState::CancellingStart) {
            self.finish_cancelled_voice_start(attempt, cx);
        } else if matches!(self.voice_state, SeatVoiceState::Starting) {
            if error.is_simulated_preview() {
                self.voice_state = SeatVoiceState::Idle;
            } else {
                self.voice_state = SeatVoiceState::Failed;
                let model_missing = is_model_missing(error);
                let start_availability_watch =
                    model_missing && !self.voice_model_availability.is_missing();
                self.voice_model_availability = if model_missing {
                    VoiceModelAvailability::Missing
                } else {
                    VoiceModelAvailability::Available
                };
                self.composer_error = Some(voice_error_message(error));
                if start_availability_watch {
                    self.watch_for_voice_model(cx);
                }
            }
            self.voice_context = None;
        } else {
            return;
        }
        cx.notify();
    }

    fn watch_for_voice_model(&self, cx: &mut Context<Self>) {
        let data = self.data.clone();
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(MODEL_AVAILABILITY_POLL_INTERVAL)
                    .await;
                let assets_present = data.voice_model_assets_present().await.unwrap_or(false);
                let still_waiting = this
                    .update(cx, |this, cx| {
                        if !this.voice_model_availability.is_missing() {
                            return false;
                        }
                        if assets_present {
                            this.voice_model_availability = VoiceModelAvailability::Available;
                            if this.composer_error.as_deref() == Some(MODEL_MISSING_MESSAGE) {
                                this.composer_error = None;
                            }
                            cx.notify();
                            return false;
                        }
                        true
                    })
                    .unwrap_or(false);
                if !still_waiting {
                    break;
                }
            }
        })
        .detach();
    }

    fn finish_cancelled_voice_start(&mut self, attempt: u64, cx: &mut Context<Self>) {
        let is_current = self
            .voice_context
            .as_ref()
            .is_some_and(|context| context.attempt == attempt)
            && matches!(self.voice_state, SeatVoiceState::CancellingStart);
        if !is_current {
            return;
        }
        self.voice_context = None;
        self.voice_state = SeatVoiceState::Idle;
        cx.notify();
    }

    pub(super) fn stop_voice_capture(&mut self, cx: &mut Context<Self>) {
        let SeatVoiceState::Recording { session, .. } = self.voice_state else {
            return;
        };
        let Some(attempt) = self.voice_context.as_ref().map(|context| context.attempt) else {
            return;
        };
        self.dictate_key_phase = crate::voice_controls::DictateKeyPhase::Idle;
        self.voice_state = SeatVoiceState::Transcribing { session };
        let data = self.data.clone();
        let window = self.window_handle;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = data.stop_voice_capture(session).await;
            let _ = cx.update_window(window, |_, window, app| {
                let _ = this.update(app, |this, app| {
                    let Some(context) = this.voice_context.clone() else { return; };
                    if !transcription_completion_is_current(
                        this.voice_state,
                        context.attempt,
                        attempt,
                        session,
                    ) {
                        return;
                    }
                    if context.target.project() != this.target.project
                        || context.target.seat() != Some(this.target.seat)
                        || context.target.target_id() != this.voice_target_id
                        || context.target.draft_revision() != DraftRevision::new(this.voice_revision)
                    {
                        this.voice_context = None;
                        this.voice_state = SeatVoiceState::Failed;
                        this.composer_error = Some("The composer changed during recording. The transcript was not inserted. Record again.".to_owned());
                        app.notify();
                        return;
                    }
                    match result {
                        Ok(VoiceUpdate::Draft {
                            target,
                            text,
                            reached_duration_limit,
                            ..
                        }) if target == context.target => {
                            let mut replacement = context.previous_text.clone();
                            let range = context.selection.clone();
                            if range.start <= range.end && range.end <= replacement.len()
                                && replacement.is_char_boundary(range.start)
                                && replacement.is_char_boundary(range.end)
                            {
                                replacement.replace_range(range.clone(), text.as_str());
                                let cursor = range.start + text.as_str().len();
                                this.voice_previous_text = Some(context.previous_text);
                                this.voice_inserted_text = Some(replacement.clone());
                                this.voice_context = None;
                                this.voice_state = SeatVoiceState::Draft;
                                this.composer_error = None;
                                this.editor.update(app, |editor, app| {
                                    editor.replace_all(replacement, window, app);
                                    editor.set_selected_range(cursor..cursor, app);
                                });
                                if reached_duration_limit {
                                    this.composer_notice = Some(
                                        crate::voice_controls::duration_limit_notice(),
                                    );
                                }
                            } else {
                                this.voice_context = None;
                                this.voice_state = SeatVoiceState::Failed;
                                this.composer_error = Some("The composer selection changed. The transcript was not inserted. Record again.".to_owned());
                            }
                        }
                        Ok(_) => {
                            this.voice_context = None;
                            this.voice_state = SeatVoiceState::Failed;
                            this.composer_error = Some("No transcript was produced. You can record again.".to_owned());
                        }
                        Err(error) => {
                            this.voice_context = None;
                            this.voice_state = SeatVoiceState::Failed;
                            let model_missing = is_model_missing(&error);
                            let start_availability_watch = model_missing
                                && !this.voice_model_availability.is_missing();
                            this.voice_model_availability = if model_missing {
                                VoiceModelAvailability::Missing
                            } else {
                                VoiceModelAvailability::Available
                            };
                            this.composer_error = Some(voice_error_message(&error));
                            if start_availability_watch {
                                this.watch_for_voice_model(app);
                            }
                        }
                    }
                    app.notify();
                });
            });
        }).detach();
    }

    pub(super) fn cancel_voice_capture(&mut self, cx: &mut Context<Self>) {
        if matches!(self.voice_state, SeatVoiceState::CancellingStart) {
            return;
        }
        let cancellation = self.voice_context.as_ref().and_then(|context| {
            matches!(self.voice_state, SeatVoiceState::Starting)
                .then(|| context.cancellation.clone())
        });
        if let Some(cancellation) = cancellation {
            cancellation.cancel();
            if cancellation.capture_start_was_admitted() {
                self.voice_state = SeatVoiceState::CancellingStart;
                cx.notify();
                return;
            }
        } else if let Some(context) = &self.voice_context {
            context.cancellation.cancel();
        }
        let session = match self.voice_state {
            SeatVoiceState::Recording { session, .. }
            | SeatVoiceState::Transcribing { session } => Some(session),
            _ => None,
        };
        self.voice_attempt = self.voice_attempt.wrapping_add(1);
        self.voice_state = SeatVoiceState::Idle;
        self.voice_context = None;
        self.voice_previous_text = None;
        self.voice_inserted_text = None;
        if let Some(session) = session {
            let data = self.data.clone();
            cx.spawn(async move |_, _| {
                let _ = data.cancel_voice_capture(session).await;
            })
            .detach();
        }
        cx.notify();
    }

    pub(super) fn discard_voice_draft(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !matches!(self.voice_state, SeatVoiceState::Draft) {
            return;
        }
        let current = self.editor.read(cx).value().to_string();
        let restore = self.voice_inserted_text.as_deref() == Some(current.as_str());
        self.voice_state = SeatVoiceState::Idle;
        self.voice_inserted_text = None;
        if restore {
            if let Some(previous) = self.voice_previous_text.take() {
                self.editor
                    .update(cx, |editor, cx| editor.replace_all(previous, window, cx));
            }
        } else {
            self.voice_previous_text = None;
        }
        cx.notify();
    }

    fn start_voice_monitor(
        attempt: u64,
        session: VoiceSessionId,
        window: gpui::AnyWindowHandle,
        cx: &mut Context<Self>,
    ) {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(MONITOR_INTERVAL).await;
                let keep_running = cx.update_window(window, |_, _, app| {
                    this.update(app, |this, app| {
                        let started = match this.voice_state {
                            SeatVoiceState::Recording {
                                session: active,
                                started,
                            } if active == session
                                && this
                                    .voice_context
                                    .as_ref()
                                    .is_some_and(|context| context.attempt == attempt) =>
                            {
                                started
                            }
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
}

fn transcription_completion_is_current(
    state: SeatVoiceState,
    context_attempt: u64,
    completion_attempt: u64,
    completion_session: VoiceSessionId,
) -> bool {
    context_attempt == completion_attempt
        && matches!(state, SeatVoiceState::Transcribing { session } if session == completion_session)
}

fn voice_error_message(error: &VoiceTaskError) -> String {
    match error {
        VoiceTaskError::Operation(hull_runtime::VoiceOperationError::ModelMissing) => MODEL_MISSING_MESSAGE.to_owned(),
        VoiceTaskError::Operation(hull_runtime::VoiceOperationError::ModelUnavailable) => "The local voice model is unavailable. Check the installation and try again.".to_owned(),
        VoiceTaskError::Operation(hull_runtime::VoiceOperationError::MicrophoneUnavailable) => "Microphone access or the input device is unavailable. Check system permission and try again.".to_owned(),
        VoiceTaskError::Operation(hull_runtime::VoiceOperationError::Busy) => "Another voice session is already active. Cancel it before recording again.".to_owned(),
        VoiceTaskError::Operation(hull_runtime::VoiceOperationError::RuntimeStopping) | VoiceTaskError::ExecutorStopped => "Hull is shutting down. Reopen the seat composer to record again.".to_owned(),
        VoiceTaskError::Operation(hull_runtime::VoiceOperationError::Cancelled) => "Recording was cancelled. Your typed text is unchanged.".to_owned(),
        _ => "Voice capture or local transcription failed. Your typed text is unchanged. Try again.".to_owned(),
    }
}

fn is_model_missing(error: &VoiceTaskError) -> bool {
    matches!(
        error,
        VoiceTaskError::Operation(hull_runtime::VoiceOperationError::ModelMissing)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stale_transcription_cannot_clear_a_new_seat_recording() {
        let session = VoiceSessionId::new();
        assert!(!transcription_completion_is_current(
            SeatVoiceState::Recording {
                session,
                started: Instant::now(),
            },
            2,
            1,
            session,
        ));
    }
}
