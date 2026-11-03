use std::time::{Duration, Instant};
use std::{ops::Range, rc::Rc};

use gpui::{AppContext, Context, Window, div, prelude::*};
use hull_core::{
    DraftRevision, VoiceCancellation, VoiceSessionId, VoiceTarget, VoiceTargetId, VoiceUpdate,
};

use super::DecisionsView;
use crate::{
    composer_pill::Listener,
    keymap::{ActionId, KeymapState},
    theme::Theme,
    voice_controls::{VoiceControlHandlers, VoiceControlState, render_voice_controls},
};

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
    pub(super) dictate_pending: bool,
    pub(super) dictate_hold_active: bool,
    pub(super) dictate_generation: u64,
}

impl Default for InboxVoice {
    fn default() -> Self {
        Self {
            state: VoiceState::Idle,
            target_id: VoiceTargetId::new(),
            revision: DraftRevision::new(0),
            context: None,
            dictate_pending: false,
            dictate_hold_active: false,
            dictate_generation: 0,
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
    #[cfg(target_os = "macos")]
    pub(crate) fn release_hold_to_talk(&mut self, cx: &mut Context<Self>) {
        self.inbox_voice.dictate_pending = false;
        self.inbox_voice.dictate_generation = self.inbox_voice.dictate_generation.wrapping_add(1);
        if self.inbox_voice.dictate_hold_active {
            self.inbox_voice.dictate_hold_active = false;
            self.toggle_answer_recording(cx);
        }
    }

    pub(super) fn handle_dictate_key_down(
        &mut self,
        event: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let matches = cx
            .try_global::<KeymapState>()
            .is_some_and(|state| crate::keymap::matches_state(event, ActionId::Dictate, state));
        if !matches {
            return false;
        }
        if event.is_held {
            window.prevent_default();
            return true;
        }
        let enabled = cx
            .try_global::<crate::voice_preferences::VoicePreferences>()
            .is_none_or(|preferences| preferences.hold_to_talk);
        if enabled {
            self.inbox_voice.dictate_pending = true;
            self.inbox_voice.dictate_generation =
                self.inbox_voice.dictate_generation.wrapping_add(1);
            let generation = self.inbox_voice.dictate_generation;
            cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(crate::voice_controls::HOLD_TO_TALK_THRESHOLD)
                    .await;
                let _ = this.update(cx, |this, cx| {
                    let voice = &mut this.inbox_voice;
                    if voice.dictate_pending && voice.dictate_generation == generation {
                        voice.dictate_pending = false;
                        voice.dictate_hold_active = true;
                        this.record_answer(cx);
                    }
                });
            })
            .detach();
        } else {
            self.toggle_answer_recording(cx);
        }
        window.prevent_default();
        true
    }

    pub(crate) fn handle_dictate_key_up(&mut self, key: &str, cx: &mut Context<Self>) -> bool {
        if !matches!(
            key.to_ascii_lowercase().as_str(),
            "d" | "shift" | "cmd" | "meta" | "super"
        ) {
            return false;
        }
        if self.inbox_voice.dictate_pending {
            self.inbox_voice.dictate_pending = false;
            self.inbox_voice.dictate_generation =
                self.inbox_voice.dictate_generation.wrapping_add(1);
            self.toggle_answer_recording(cx);
            return true;
        }
        if self.inbox_voice.dictate_hold_active {
            self.inbox_voice.dictate_hold_active = false;
            self.toggle_answer_recording(cx);
            return true;
        }
        false
    }

    fn toggle_answer_recording(&mut self, cx: &mut Context<Self>) {
        match self.inbox_voice.state {
            VoiceState::Idle | VoiceState::Draft | VoiceState::Failed => self.record_answer(cx),
            VoiceState::Starting | VoiceState::CancellingStart => self.cancel_answer_recording(cx),
            VoiceState::Recording { .. } => self.stop_answer_recording(cx),
            VoiceState::Transcribing { .. } => {}
        }
    }

    fn answer_voice_control_status(&self) -> (VoiceControlState, Option<String>) {
        match self.inbox_voice.state {
            VoiceState::Idle | VoiceState::Draft => (VoiceControlState::Ready, None),
            VoiceState::Failed => (VoiceControlState::Failed, None),
            VoiceState::Starting => (
                VoiceControlState::Starting,
                Some("Preparing microphone…".to_owned()),
            ),
            VoiceState::CancellingStart => (
                VoiceControlState::Cancelling,
                Some(crate::voice_controls::VOICE_CANCELING_STATUS.to_owned()),
            ),
            VoiceState::Recording { started, .. } => {
                let seconds = started
                    .elapsed()
                    .as_secs()
                    .min(hull_runtime::MAX_VOICE_RECORDING_DURATION.as_secs());
                let status = if self.inbox_voice.dictate_hold_active {
                    let remaining = hull_runtime::MAX_VOICE_RECORDING_DURATION
                        .as_secs()
                        .saturating_sub(seconds);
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
            VoiceState::Transcribing { .. } => (
                VoiceControlState::Transcribing,
                Some("Transcribing…".to_owned()),
            ),
        }
    }

    pub(super) fn render_answer_voice_controls(
        &self,
        window: &Window,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let can_record = self.state.can_answer() && self.editor_decision == self.state.selected;
        let hold_to_talk_enabled = cx
            .try_global::<crate::voice_preferences::VoicePreferences>()
            .is_none_or(|preferences| preferences.hold_to_talk);
        let (state, status) = self.answer_voice_control_status();
        let hold_press: Option<Listener> = if hold_to_talk_enabled {
            Some(Rc::new(cx.listener(|this, _, _, cx| {
                if cx
                    .try_global::<crate::voice_preferences::VoicePreferences>()
                    .is_none_or(|preferences| preferences.hold_to_talk)
                    && !this.inbox_voice.dictate_pending
                {
                    this.inbox_voice.dictate_pending = true;
                    this.inbox_voice.dictate_generation =
                        this.inbox_voice.dictate_generation.wrapping_add(1);
                    let generation = this.inbox_voice.dictate_generation;
                    cx.spawn(async move |this, cx| {
                        cx.background_executor()
                            .timer(crate::voice_controls::HOLD_TO_TALK_THRESHOLD)
                            .await;
                        let _ = this.update(cx, |this, cx| {
                            if this.inbox_voice.dictate_pending
                                && this.inbox_voice.dictate_generation == generation
                            {
                                this.inbox_voice.dictate_pending = false;
                                this.inbox_voice.dictate_hold_active = true;
                                this.record_answer(cx);
                            }
                        });
                    })
                    .detach();
                }
            })))
        } else {
            None
        };
        let handlers = VoiceControlHandlers {
            record: Some(Rc::new(
                cx.listener(|this, _, _, cx| this.record_answer(cx)),
            )),
            stop: Some(Rc::new(cx.listener(|this, _, _, cx| {
                this.stop_answer_recording(cx);
            }))),
            cancel: Some(Rc::new(cx.listener(|this, _, _, cx| {
                this.cancel_answer_recording(cx);
            }))),
            discard: None,
            hold_press,
            hold_release: Some(Rc::new(cx.listener(|this, _, _, cx| {
                if this.inbox_voice.dictate_pending {
                    this.inbox_voice.dictate_pending = false;
                    this.inbox_voice.dictate_generation =
                        this.inbox_voice.dictate_generation.wrapping_add(1);
                }
                if this.inbox_voice.dictate_hold_active {
                    this.inbox_voice.dictate_hold_active = false;
                    this.toggle_answer_recording(cx);
                }
            }))),
        };
        let shortcut = cx
            .try_global::<KeymapState>()
            .and_then(|keymap| crate::keymap::display_state_chord(ActionId::Dictate, keymap));
        div().flex().items_center().flex_shrink_0().child(
            render_voice_controls(&crate::voice_controls::VoiceControlProps {
                id_prefix: "inbox",
                state,
                preview: crate::voice_controls::VoiceControlPreview::Live,
                status_source: crate::voice_controls::VoiceStatusSource::Fixture,
                recording_cancel_visibility:
                    crate::voice_controls::RecordingCancelVisibility::Visible,
                status,
                disabled_reason: (!can_record)
                    .then(|| "Voice input is unavailable for this question".to_owned()),
                shortcut,
                handlers: &handlers,
                record_enabled: can_record,
                focus_handles: None,
                action_focus: Some(&self.voice_focus_handle),
                stop_focus: Some(&self.voice_stop_focus_handle),
                theme,
                window: Some(window),
            })
            .unwrap_or_else(|| div().into_any_element()),
        )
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
                        this.finish_answer_capture_start_error(attempt, &error, cx);
                    });
                }
            }
        })
        .detach();
    }

    fn finish_answer_capture_start_error(
        &mut self,
        attempt: VoiceTargetId,
        error: &crate::shell::runtime_data::VoiceTaskError,
        cx: &mut Context<Self>,
    ) {
        if self
            .inbox_voice
            .context
            .as_ref()
            .is_none_or(|context| context.attempt != attempt)
        {
            return;
        }
        self.inbox_voice.context = None;
        if matches!(self.inbox_voice.state, VoiceState::CancellingStart)
            || error.is_simulated_preview()
        {
            self.inbox_voice.state = VoiceState::Idle;
        } else {
            self.inbox_voice.state = VoiceState::Failed;
            self.state.answer_status = Some(voice_error_message(error));
        }
        cx.notify();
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
                        if started.elapsed() >= hull_runtime::MAX_VOICE_RECORDING_DURATION {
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
        self.inbox_voice.dictate_hold_active = false;
        self.inbox_voice.state = VoiceState::Transcribing { session };
        let data = self.data.clone();
        let window = self.window_handle;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = data.stop_voice_capture(session).await;
            let _ = cx.update_window(window, |_, window, app| {
                let _ = this.update(app, |this, app| {
                    this.finish_answer_transcription(attempt, session, result, window, app);
                });
            });
        })
        .detach();
    }

    fn finish_answer_transcription(
        &mut self,
        attempt: VoiceTargetId,
        session: VoiceSessionId,
        result: Result<VoiceUpdate, crate::shell::runtime_data::VoiceTaskError>,
        window: &mut gpui::Window,
        cx: &mut Context<Self>,
    ) {
        let Some(context) = self.inbox_voice.context.clone() else {
            return;
        };
        if !transcription_attempt_is_current(
            attempt,
            session,
            context.attempt,
            self.inbox_voice.state,
        ) {
            return;
        }
        let decision_pin = context.target.decision();
        let current = self.state.can_answer()
            && decision_pin.is_some_and(|(id, revision)| {
                self.state.selected().is_some_and(|snapshot| {
                    snapshot.request.id == id && snapshot.request.revision == revision
                })
            })
            && self.editor_decision == decision_pin.map(|(id, _)| id)
            && self.inbox_voice.target_id == context.target.target_id()
            && self.inbox_voice.revision == context.target.draft_revision();
        if !current {
            self.inbox_voice.context = None;
            self.inbox_voice.state = VoiceState::Failed;
            self.state.answer_status = Some("The answer changed during recording. The transcript was not inserted. Record again.".to_owned());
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
                if let Some((replacement, cursor)) =
                    replace_at_selection(&context.previous_text, context.selection, text.as_str())
                {
                    self.inbox_voice.context = None;
                    self.inbox_voice.state = VoiceState::Draft;
                    self.state.draft.clone_from(&replacement);
                    self.state.answer_status = Some(
                        "Transcript added to the editable answer. Review it before answering."
                            .to_owned(),
                    );
                    self.editor.update(cx, |editor, cx| {
                        editor.replace_all(replacement, window, cx);
                        editor.set_selected_range(cursor..cursor, cx);
                    });
                    if reached_duration_limit {
                        self.notices.confirm_action(
                            crate::voice_controls::duration_limit_notice(),
                            Instant::now(),
                        );
                    }
                } else {
                    self.inbox_voice.context = None;
                    self.inbox_voice.state = VoiceState::Failed;
                    self.state.answer_status = Some(
                        "The answer selection changed. The transcript was not inserted.".to_owned(),
                    );
                }
            }
            Ok(_) => {
                self.inbox_voice.context = None;
                self.inbox_voice.state = VoiceState::Failed;
                self.state.answer_status =
                    Some("No transcript was produced. You can record again.".to_owned());
            }
            Err(error) => {
                self.inbox_voice.context = None;
                self.inbox_voice.state = VoiceState::Failed;
                self.state.answer_status = Some(voice_error_message(&error));
            }
        }
        cx.notify();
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
        VoiceTaskError::Operation(hull_runtime::VoiceOperationError::ModelMissing) => crate::voice_controls::MODEL_MISSING_MESSAGE.to_owned(),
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

    impl super::DecisionsView {
        pub(crate) fn seed_active_voice_for_escape_test(
            &mut self,
            project: hull_core::ProjectId,
            recording: bool,
            window: &mut gpui::Window,
            cx: &mut gpui::Context<Self>,
        ) -> hull_core::VoiceCancellation {
            let cancellation = hull_core::VoiceCancellation::new();
            self.detail_open = false;
            self.inbox_voice.context = Some(super::VoiceContext {
                attempt: hull_core::VoiceTargetId::new(),
                target: hull_core::VoiceTarget::decision_answer(
                    project,
                    None,
                    None,
                    self.inbox_voice.target_id,
                    self.inbox_voice.revision,
                    hull_core::DecisionId::new(),
                    hull_core::DecisionRevision::FIRST,
                ),
                cancellation: cancellation.clone(),
                selection: 0..0,
                previous_text: String::new(),
            });
            self.inbox_voice.state = if recording {
                VoiceState::Recording {
                    session: VoiceSessionId::new(),
                    started: std::time::Instant::now(),
                }
            } else {
                VoiceState::Starting
            };
            self.focus_handle.focus(window, cx);
            cx.notify();
            cancellation
        }
    }

    fn isolated_inbox_runtime_data(
        root: &std::path::Path,
        project: hull_core::ProjectId,
    ) -> (
        crate::shell::runtime_data::RuntimeProjectData,
        tokio::runtime::Runtime,
    ) {
        let runtime = hull_runtime::Runtime::new(
            hull_runtime::Store::open(root.join("inbox-voice-fixture.sqlite")).expect("test store"),
            root.join("artifacts"),
            vec![],
            vec![],
        )
        .expect("test runtime without providers");
        let executor = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .expect("test executor");
        executor
            .block_on(runtime.submit(hull_runtime::RuntimeCommand::CreateProject {
                command_id: hull_core::CommandId::new(),
                project,
                name: "Inbox simulated voice fixture".into(),
                root: Some(root.to_owned()),
            }))
            .expect("test project");
        let data = crate::shell::runtime_data::RuntimeProjectData::for_test(
            runtime,
            executor.handle().clone(),
            project,
            "Inbox simulated voice fixture",
        );
        (data, executor)
    }

    #[test]
    #[cfg(target_os = "macos")]
    fn simulated_inbox_voice_capture_fixture_keeps_status_visible_and_controls_inert() {
        for setting in ["ready", "recording", "transcribing"] {
            crate::voice_controls::run_capture_fixture_child(
                "decisions_view::voice::tests::simulated_inbox_voice_capture_fixture_child",
                setting,
            );
        }
    }

    #[gpui::test]
    #[ignore = "Runs in a fresh process for one SIMULATED fixture state at a time."]
    fn simulated_inbox_voice_capture_fixture_child(test_cx: &mut gpui::TestAppContext) {
        use gpui::Modifiers;
        use hull_core::ProjectId;

        test_cx.executor().allow_parking();
        test_cx.update(gpui_kit::init);
        test_cx.update(|cx| cx.set_global(crate::keymap::KeymapState::default()));

        let state = crate::voice_controls::capture_fixture_state()
            .expect("the child process receives one simulated fixture state");
        let (button_selector, status_selector) = match state {
            crate::voice_controls::VoiceControlState::Ready => ("inbox.voice-record", None),
            crate::voice_controls::VoiceControlState::Recording => {
                ("inbox.voice-stop", Some("inbox.voice-recording-clock"))
            }
            crate::voice_controls::VoiceControlState::Transcribing => {
                ("inbox.voice-cancel", Some("inbox.voice-status"))
            }
            other => panic!("unexpected simulated fixture state: {other:?}"),
        };

        let root = tempfile::tempdir().expect("isolated Inbox fixture data directory");
        let project = ProjectId::new();
        let (data, _executor) = isolated_inbox_runtime_data(root.path(), project);
        let (view, window) = test_cx.add_window_view(move |window, cx| {
            super::super::DecisionsView::new(
                data,
                hull_runtime::DecisionInboxFilter::WaitingOnYou,
                false,
                window,
                cx,
            )
        });

        window.update(|window, cx| {
            view.update(cx, |view, cx| {
                view.load_task = None;
                let (mut snapshot, _) = crate::decisions::tests::fixture();
                snapshot.request.scope =
                    hull_core::Scope::new(project, None, None).expect("project scope");
                let decision = snapshot.request.id;
                view.state.rows = vec![snapshot];
                view.state.authorized_projects = vec![project];
                view.state.status = crate::decisions::InboxStatus::Ready;
                view.state.inbox_count = crate::decisions::InboxCountState::Ready(1);
                assert!(view.state.select(Some(decision)));
                view.detail_open = true;
                view.editor_decision = Some(decision);
                view.inbox_voice.state = VoiceState::Idle;
                view.inbox_voice.context = None;
                cx.notify();
            });
            window.draw(cx).clear(cx);
        });

        assert!(
            window.debug_bounds("inbox.voice-simulated").is_some(),
            "the mounted Inbox preview must keep its SIMULATED marker"
        );
        if let Some(selector) = status_selector {
            assert!(
                window.debug_bounds(selector).is_some(),
                "the mounted Inbox preview must keep its simulated state text"
            );
        }
        let control = window
            .debug_bounds(button_selector)
            .expect("the simulated voice action is rendered");
        window.simulate_click(control.center(), Modifiers::default());

        let unchanged = window.update(|_, cx| {
            let view = view.read(cx);
            (
                view.inbox_voice.state,
                view.inbox_voice.context.is_none(),
                view.state.draft.is_empty(),
                view.answer_task.is_none(),
            )
        });
        assert!(matches!(unchanged.0, VoiceState::Idle));
        assert!(
            unchanged.1,
            "the fixture click does not create a voice context"
        );
        assert!(
            unchanged.2,
            "the fixture click does not mutate the answer draft"
        );
        assert!(
            unchanged.3,
            "the fixture click does not start answer submission"
        );
    }

    #[gpui::test]
    #[allow(
        clippy::too_many_lines,
        reason = "Exercises stale and valid completion through the mounted Inbox lifecycle."
    )]
    fn mounted_inbox_rejects_stale_completion_and_inserts_current_transcript(
        test_cx: &mut gpui::TestAppContext,
    ) {
        use crate::shell::runtime_data::RuntimeProjectData;
        use gpui::AppContext;
        use hull_core::{
            CommandId, ProjectId, TranscriptText, VoiceCancellation, VoiceTarget, VoiceUpdate,
        };
        use hull_runtime::{Runtime, RuntimeCommand, Store};

        test_cx.executor().allow_parking();
        test_cx.update(gpui_kit::init);
        test_cx.update(|cx| cx.set_global(crate::keymap::KeymapState::default()));

        let root = tempfile::tempdir().expect("voice test data directory");
        let project = ProjectId::new();
        let runtime = Runtime::new(
            Store::open(root.path().join("inbox-voice-race.sqlite")).expect("test store"),
            root.path().join("artifacts"),
            vec![],
            vec![],
        )
        .expect("test runtime");
        let executor = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .expect("test executor");
        executor
            .block_on(runtime.submit(RuntimeCommand::CreateProject {
                command_id: CommandId::new(),
                project,
                name: "Inbox voice race test".into(),
                root: Some(root.path().to_owned()),
            }))
            .expect("test project");
        let data = RuntimeProjectData::for_test(
            runtime,
            executor.handle().clone(),
            project,
            "Inbox voice race test",
        );
        let test_driver = test_cx.clone();
        let (view, window) = test_cx.add_window_view(move |window, cx| {
            super::super::DecisionsView::new(
                data,
                hull_runtime::DecisionInboxFilter::WaitingOnYou,
                false,
                window,
                cx,
            )
        });

        let (completion_tx, completion_rx) = tokio::sync::oneshot::channel();
        let (new_attempt, new_session, new_target) = window.update(|window, cx| {
            view.update(cx, |view, cx| {
                view.load_task = None;
                let (mut snapshot, _) = crate::decisions::tests::fixture();
                snapshot.request.scope =
                    hull_core::Scope::new(project, None, None).expect("project scope");
                let decision = snapshot.request.id;
                view.state.rows = vec![snapshot.clone()];
                view.state.authorized_projects = vec![project];
                view.state.status = crate::decisions::InboxStatus::Ready;
                view.state.inbox_count = crate::decisions::InboxCountState::Ready(1);
                assert!(view.state.select(Some(decision)));
                view.detail_open = true;
                view.editor_decision = Some(decision);

                let previous_text = "prefix target suffix".to_owned();
                view.editor.update(cx, |editor, cx| {
                    editor.set_value(previous_text.clone(), window, cx);
                    editor.set_selected_range(7..13, cx);
                });
                view.state.draft.clone_from(&previous_text);
                let target_id = hull_core::VoiceTargetId::new();
                let revision = view.inbox_voice.revision;
                let target = VoiceTarget::decision_answer(
                    project,
                    None,
                    None,
                    target_id,
                    revision,
                    decision,
                    snapshot.request.revision,
                );
                let old_attempt = hull_core::VoiceTargetId::new();
                let old_session = VoiceSessionId::new();
                view.inbox_voice.context = Some(super::VoiceContext {
                    attempt: old_attempt,
                    target: target.clone(),
                    cancellation: VoiceCancellation::new(),
                    selection: 7..13,
                    previous_text: previous_text.clone(),
                });
                view.inbox_voice.target_id = target_id;
                view.inbox_voice.revision = revision;
                view.inbox_voice.state = VoiceState::Transcribing {
                    session: old_session,
                };

                let window_handle = view.window_handle;
                cx.spawn(async move |this, cx| {
                    let Ok(result) = completion_rx.await else {
                        return;
                    };
                    let _ = cx.update_window(window_handle, |_, window, app| {
                        let _ = this.update(app, |this, app| {
                            this.finish_answer_transcription(
                                old_attempt,
                                old_session,
                                result,
                                window,
                                app,
                            );
                        });
                    });
                })
                .detach();

                view.cancel_answer_recording(cx);
                let new_attempt = hull_core::VoiceTargetId::new();
                let new_session = VoiceSessionId::new();
                view.inbox_voice.context = Some(super::VoiceContext {
                    attempt: new_attempt,
                    target: target.clone(),
                    cancellation: VoiceCancellation::new(),
                    selection: 7..13,
                    previous_text,
                });
                view.inbox_voice.state = VoiceState::Transcribing {
                    session: new_session,
                };
                (new_attempt, new_session, target)
            })
        });

        completion_tx
            .send(Err(crate::shell::runtime_data::VoiceTaskError::Operation(
                hull_runtime::VoiceOperationError::Cancelled,
            )))
            .expect("delayed completion receiver remains alive");
        test_driver.run_until_parked();

        let current = window.update(|_, cx| {
            let view = view.read(cx);
            (
                view.inbox_voice
                    .context
                    .as_ref()
                    .map(|context| context.attempt),
                view.inbox_voice.state,
                view.state.answer_status.clone(),
                view.notices.toast.as_ref().map(|toast| toast.text.clone()),
            )
        });
        assert_eq!(current.0, Some(new_attempt));
        assert!(
            matches!(current.1, VoiceState::Transcribing { session } if session == new_session)
        );
        assert_eq!(
            current.2.as_deref(),
            Some("Recording cancelled. Your answer draft is unchanged.")
        );
        assert_eq!(
            current.3, None,
            "cancelled completion must not report a limit"
        );

        let transcript = TranscriptText::new("spoken words", 64).expect("valid transcript");
        window.update(|window, cx| {
            view.update(cx, |view, cx| {
                view.finish_answer_transcription(
                    new_attempt,
                    new_session,
                    Ok(VoiceUpdate::Draft {
                        session: new_session,
                        target: new_target,
                        text: transcript,
                        reached_duration_limit: true,
                    }),
                    window,
                    cx,
                );
            });
        });

        let inserted = window.update(|_, cx| {
            let view = view.read(cx);
            let editor = view.editor.read(cx);
            (
                view.state.draft.clone(),
                editor.value().to_string(),
                editor.selected_range(),
                view.inbox_voice.state,
                view.state.answer_status.clone(),
                view.answer_task.is_none(),
                view.confirmation.is_none(),
                view.notices.toast.as_ref().map(|toast| toast.text.clone()),
            )
        });
        assert_eq!(inserted.0, "prefix spoken words suffix");
        assert_eq!(inserted.1, "prefix spoken words suffix");
        assert_eq!(inserted.2, 19..19);
        assert!(matches!(inserted.3, VoiceState::Draft));
        assert_eq!(
            inserted.4.as_deref(),
            Some("Transcript added to the editable answer. Review it before answering.")
        );
        assert!(
            inserted.5,
            "transcript completion must not submit an answer"
        );
        assert!(
            inserted.6,
            "transcript completion must not open confirmation"
        );
        assert_eq!(
            inserted.7.as_deref(),
            Some("Stopped at 60 seconds. Dictate again to continue.")
        );
    }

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
