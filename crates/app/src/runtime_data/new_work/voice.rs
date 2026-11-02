use std::{
    ops::Range,
    rc::Rc,
    time::{Duration, Instant},
};

use gpui::{AppContext, Context, Window};
use hull_core::{VoiceCancellation, VoiceSessionId, VoiceTarget, VoiceUpdate};

use super::NewWorkComposer;
use crate::{shell::runtime_data::bootstrap::VoiceTaskError, voice_controls::VoiceControlState};

pub(super) fn hold_press_handler(
    cx: &mut Context<NewWorkComposer>,
) -> crate::composer_pill::Listener {
    Rc::new(cx.listener(|this, _, _, cx| {
        if cx
            .try_global::<crate::voice_preferences::VoicePreferences>()
            .is_none_or(|preferences| preferences.hold_to_talk)
            && this.dictate_key_phase == crate::voice_controls::DictateKeyPhase::Idle
        {
            this.dictate_key_phase = crate::voice_controls::DictateKeyPhase::Pending;
            this.dictate_key_generation = this.dictate_key_generation.wrapping_add(1);
            let generation = this.dictate_key_generation;
            cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(crate::voice_controls::HOLD_TO_TALK_THRESHOLD)
                    .await;
                let _ = this.update(cx, |this, cx| {
                    if this.dictate_key_phase == crate::voice_controls::DictateKeyPhase::Pending
                        && this.dictate_key_generation == generation
                    {
                        this.dictate_key_phase = crate::voice_controls::DictateKeyPhase::Holding;
                        this.begin_voice_capture(cx);
                    }
                });
            })
            .detach();
        }
    }))
}

pub(super) fn hold_release_handler(
    cx: &mut Context<NewWorkComposer>,
) -> crate::composer_pill::Listener {
    Rc::new(cx.listener(|this, _, _, cx| {
        if this.dictate_key_phase == crate::voice_controls::DictateKeyPhase::Pending {
            this.dictate_key_phase = crate::voice_controls::DictateKeyPhase::Idle;
            this.dictate_key_generation = this.dictate_key_generation.wrapping_add(1);
        }
        if this.dictate_key_phase == crate::voice_controls::DictateKeyPhase::Holding {
            this.dictate_key_phase = crate::voice_controls::DictateKeyPhase::Idle;
            this.toggle_voice_capture(cx);
        }
    }))
}

const MAX_RECORDING: Duration = hull_runtime::MAX_VOICE_RECORDING_DURATION;
const MONITOR_INTERVAL: Duration = Duration::from_millis(250);

async fn wait_for_monitor_interval(executor: &gpui::BackgroundExecutor) {
    executor.timer(MONITOR_INTERVAL).await;
}

#[derive(Clone, Copy, Debug)]
pub(super) enum VoiceState {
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

#[derive(Clone)]
pub(super) struct VoiceContext {
    attempt: u64,
    target: VoiceTarget,
    cancellation: VoiceCancellation,
    selection: Range<usize>,
    previous_text: String,
}

impl NewWorkComposer {
    pub(super) fn voice_control_presentation(&self) -> (VoiceControlState, Option<String>) {
        match self.voice_state {
            VoiceState::Idle => (VoiceControlState::Ready, None),
            VoiceState::Starting => (
                VoiceControlState::Starting,
                Some("Preparing local transcription and microphone…".to_owned()),
            ),
            VoiceState::CancellingStart => (
                VoiceControlState::Cancelling,
                Some(crate::voice_controls::VOICE_CANCELING_STATUS.to_owned()),
            ),
            VoiceState::Recording { started, .. } => {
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
            VoiceState::Transcribing { .. } => (
                VoiceControlState::Transcribing,
                Some("Transcribing…".to_owned()),
            ),
            VoiceState::Draft => (
                if self.voice_draft_edited {
                    VoiceControlState::DraftEdited
                } else {
                    VoiceControlState::Draft
                },
                Some(if self.voice_draft_edited {
                    "Edited transcript text will be kept. Run remains a separate action.".to_owned()
                } else {
                    "Voice draft · editable. Run remains a separate action.".to_owned()
                }),
            ),
            VoiceState::Failed => (VoiceControlState::Failed, self.status.error.clone()),
        }
    }

    pub(super) fn begin_voice_capture(&mut self, cx: &mut Context<Self>) {
        if !matches!(self.voice_state, VoiceState::Idle | VoiceState::Failed) {
            return;
        }
        self.status.routine_notice = None;
        let Some(project) = self.status.selected_project else {
            self.status.error = Some("Choose a project before recording.".to_owned());
            self.voice_state = VoiceState::Failed;
            cx.notify();
            return;
        };
        let seat = self.drafts.get(&project).and_then(|draft| draft.seat);
        self.voice_attempt = self.voice_attempt.checked_add(1).unwrap_or(1);
        let attempt = self.voice_attempt;
        let target = VoiceTarget::NewWork {
            project,
            seat,
            target: self.voice_target_id,
            draft_revision: self.draft_revision,
        };
        let cancellation = VoiceCancellation::new();
        let previous_text = self.editor.read(cx).value().to_string();
        let selection = self.editor.read(cx).selected_range();
        self.voice_context = Some(VoiceContext {
            attempt,
            target: target.clone(),
            cancellation: cancellation.clone(),
            selection,
            previous_text,
        });
        self.voice_state = VoiceState::Starting;
        self.status.error = None;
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
                            let current = this
                                .voice_context
                                .as_ref()
                                .is_some_and(|context| context.attempt == attempt)
                                && matches!(this.voice_state, VoiceState::Starting);
                            if !current {
                                return false;
                            }
                            this.voice_state = VoiceState::Recording {
                                session,
                                started: Instant::now(),
                            };
                            Self::start_voice_monitor(attempt, session, window, cx);
                            cx.notify();
                            true
                        })
                        .unwrap_or(false);
                    if !accepted {
                        let _ = data.cancel_voice_capture(session).await;
                        let _ = this.update(cx, |this, cx| {
                            this.finish_cancelled_start(attempt, cx);
                        });
                    }
                }
                Err(error) => {
                    let _ = this.update(cx, |this, cx| {
                        let same_attempt = this
                            .voice_context
                            .as_ref()
                            .is_some_and(|context| context.attempt == attempt);
                        if !same_attempt {
                            return;
                        }
                        if matches!(this.voice_state, VoiceState::CancellingStart) {
                            this.finish_cancelled_start(attempt, cx);
                        } else if matches!(this.voice_state, VoiceState::Starting) {
                            this.voice_context = None;
                            if error.is_simulated_preview() {
                                this.voice_state = VoiceState::Idle;
                            } else {
                                this.voice_state = VoiceState::Failed;
                                this.status.error = Some(voice_error_message(&error));
                            }
                        } else {
                            return;
                        }
                        cx.notify();
                    });
                }
            }
        })
        .detach();
    }

    fn finish_cancelled_start(&mut self, attempt: u64, cx: &mut Context<Self>) {
        let is_current = self
            .voice_context
            .as_ref()
            .is_some_and(|context| context.attempt == attempt)
            && matches!(self.voice_state, VoiceState::CancellingStart);
        if !is_current {
            return;
        }
        self.voice_context = None;
        self.voice_state = VoiceState::Failed;
        self.status.error = Some(
            "Voice startup stopped. Any captured audio was discarded; your typed text is unchanged."
                .to_owned(),
        );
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
                wait_for_monitor_interval(cx.background_executor()).await;
                let continue_monitoring = cx.update_window(window, |_, _window, app| {
                    this.update(app, |this, app| {
                        let started = match this.voice_state {
                            VoiceState::Recording {
                                session: current,
                                started,
                            } if current == session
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
                if !matches!(continue_monitoring, Ok(Ok(true))) {
                    break;
                }
            }
        })
        .detach();
    }

    pub(super) fn stop_voice_capture(&mut self, cx: &mut Context<Self>) {
        let VoiceState::Recording { session, .. } = self.voice_state else {
            return;
        };
        self.dictate_key_phase = crate::voice_controls::DictateKeyPhase::Idle;
        self.voice_state = VoiceState::Transcribing { session };
        let data = self.data.clone();
        let window = self.window_handle;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = data.stop_voice_capture(session).await;
            let _ = cx.update_window(window, |_, window, app| {
                let _ = this.update(app, |this, app| {
                    let Some(context) = this.voice_context.clone() else {
                        return;
                    };
                    if !matches!(this.voice_state, VoiceState::Transcribing { session: active } if active == session)
                        || Some(context.target.project()) != this.status.selected_project
                        || context.target.seat()
                            != this.status.selected_project.and_then(|project| {
                                this.drafts.get(&project).and_then(|draft| draft.seat)
                            })
                        || context.target.draft_revision() != this.draft_revision
                        || context.target.target_id() != this.voice_target_id
                    {
                        this.voice_context = None;
                        this.voice_state = VoiceState::Failed;
                        this.status.error = Some(
                            "The composer changed during recording. The transcript was not inserted. Record again to keep it in the right place.".to_owned(),
                        );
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
                            let Some(context) = this.voice_context.take() else {
                                return;
                            };
                            let mut replacement = context.previous_text.clone();
                            if context.selection.start <= context.selection.end
                                && context.selection.end <= replacement.len()
                                && replacement.is_char_boundary(context.selection.start)
                                && replacement.is_char_boundary(context.selection.end)
                            {
                                let insertion_at = context.selection.start + text.as_str().len();
                                replacement.replace_range(
                                    context.selection,
                                    text.as_str(),
                                );
                                this.voice_previous_text = Some(context.previous_text);
                                this.voice_draft_text = Some(replacement.clone());
                                this.voice_draft_edited = false;
                                this.voice_state = VoiceState::Draft;
                                this.status.error = None;
                                this.editor.update(app, |editor, app| {
                                    editor.replace_all(replacement, window, app);
                                    editor.set_selected_range(insertion_at..insertion_at, app);
                                });
                                if reached_duration_limit {
                                    this.status.routine_notice = Some(
                                        crate::voice_controls::duration_limit_notice(),
                                    );
                                }
                            } else {
                                this.voice_state = VoiceState::Failed;
                                this.status.error = Some(
                                    "The composer selection changed. The transcript was not inserted. Record again.".to_owned(),
                                );
                            }
                        }
                        Ok(_) => {
                            this.voice_context = None;
                            this.voice_state = VoiceState::Failed;
                            this.status.error = Some("No transcript was produced. You can record again.".to_owned());
                        }
                        Err(error) => {
                            this.voice_context = None;
                            this.voice_state = VoiceState::Failed;
                            this.status.error = Some(voice_error_message(&error));
                        }
                    }
                    app.notify();
                });
            });
        })
        .detach();
    }

    pub(super) fn cancel_voice_capture(&mut self, cx: &mut Context<Self>) {
        if matches!(self.voice_state, VoiceState::CancellingStart) {
            return;
        }
        let starting_cancellation = self.voice_context.as_ref().and_then(|context| {
            matches!(self.voice_state, VoiceState::Starting).then(|| context.cancellation.clone())
        });
        if let Some(cancellation) = &starting_cancellation {
            cancellation.cancel();
            if cancellation.capture_start_was_admitted() {
                self.voice_state = VoiceState::CancellingStart;
                self.status.error = None;
                cx.notify();
                return;
            }
        } else if let Some(context) = &self.voice_context {
            context.cancellation.cancel();
        }
        let session = match self.voice_state {
            VoiceState::Recording { session, .. } | VoiceState::Transcribing { session } => {
                Some(session)
            }
            _ => None,
        };
        self.voice_attempt = self.voice_attempt.wrapping_add(1);
        self.voice_state = VoiceState::Idle;
        self.voice_context = None;
        self.voice_previous_text = None;
        self.voice_draft_text = None;
        self.voice_draft_edited = false;
        self.status.error = None;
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
        if !matches!(self.voice_state, VoiceState::Draft) {
            return;
        }
        let current_text = self.editor.read(cx).value().to_string();
        let previous_text = self.voice_previous_text.take();
        let should_restore = previous_text.as_deref().and_then(|previous_text| {
            voice_draft_restore_text(
                previous_text,
                self.voice_draft_text.as_deref()?,
                &current_text,
                self.voice_draft_edited,
            )
        });
        self.voice_state = VoiceState::Idle;
        self.voice_draft_text = None;
        self.voice_draft_edited = false;
        if let Some(previous_text) = should_restore {
            self.editor.update(cx, |editor, cx| {
                editor.replace_all(previous_text, window, cx);
            });
        }
        cx.notify();
    }

    pub(super) fn invalidate_voice(&mut self, cx: &mut Context<Self>) {
        if matches!(self.voice_state, VoiceState::CancellingStart) {
            return;
        }
        let starting_cancellation = self.voice_context.as_ref().and_then(|context| {
            matches!(self.voice_state, VoiceState::Starting).then(|| context.cancellation.clone())
        });
        if let Some(cancellation) = &starting_cancellation {
            cancellation.cancel();
            if cancellation.capture_start_was_admitted() {
                self.voice_state = VoiceState::CancellingStart;
                self.status.error = None;
                cx.notify();
                return;
            }
        } else if let Some(context) = &self.voice_context {
            context.cancellation.cancel();
        }
        let session = match self.voice_state {
            VoiceState::Recording { session, .. } | VoiceState::Transcribing { session } => {
                Some(session)
            }
            _ => None,
        };
        self.voice_attempt = self.voice_attempt.wrapping_add(1);
        self.voice_state = VoiceState::Idle;
        self.voice_context = None;
        self.voice_previous_text = None;
        self.voice_draft_text = None;
        self.voice_draft_edited = false;
        if let Some(session) = session {
            let data = self.data.clone();
            cx.spawn(async move |_, _| {
                let _ = data.cancel_voice_capture(session).await;
            })
            .detach();
        }
        cx.notify();
    }

    pub(super) fn invalidate_voice_for_text_change(&mut self, cx: &mut Context<Self>) {
        if matches!(
            self.voice_state,
            VoiceState::Starting
                | VoiceState::CancellingStart
                | VoiceState::Recording { .. }
                | VoiceState::Transcribing { .. }
        ) {
            self.invalidate_voice(cx);
            self.status.error = Some(
                "Recording was cancelled because the composer text changed. Record again when ready.".to_owned(),
            );
        }
    }
}

fn voice_draft_restore_text(
    previous_text: &str,
    inserted_text: &str,
    current_text: &str,
    edited: bool,
) -> Option<String> {
    (!edited && current_text == inserted_text).then(|| previous_text.to_owned())
}

fn voice_error_message(error: &VoiceTaskError) -> String {
    match error {
        VoiceTaskError::Operation(hull_runtime::VoiceOperationError::ModelMissing) => {
            crate::voice_controls::MODEL_MISSING_MESSAGE.to_owned()
        }
        VoiceTaskError::Operation(hull_runtime::VoiceOperationError::ModelUnavailable) => {
            "The local voice model is unavailable. Check the installation and try again.".to_owned()
        }
        VoiceTaskError::Operation(hull_runtime::VoiceOperationError::MicrophoneUnavailable) => {
            "Microphone access or the input device is unavailable. Check system permission and try again.".to_owned()
        }
        VoiceTaskError::Operation(hull_runtime::VoiceOperationError::Busy) => {
            "Another voice session is already active. Cancel it before recording again.".to_owned()
        }
        VoiceTaskError::Operation(hull_runtime::VoiceOperationError::RuntimeStopping)
        | VoiceTaskError::ExecutorStopped => {
            "Hull is shutting down. Reopen New Work to record again.".to_owned()
        }
        VoiceTaskError::Operation(hull_runtime::VoiceOperationError::Cancelled) => {
            "Recording was cancelled. Your typed text is unchanged.".to_owned()
        }
        _ => "Voice capture or local transcription failed. Your typed text is unchanged. Try again.".to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{keymap::KeymapState, shell::AppShell};
    use gpui::{ParentElement, Render, div};
    use hull_core::ProjectId;

    struct VoiceMonitorHarness {
        composer: gpui::Entity<NewWorkComposer>,
    }

    impl Render for VoiceMonitorHarness {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl gpui::IntoElement {
            div().child(self.composer.clone())
        }
    }

    fn voice_monitor_test_data() -> (
        tempfile::TempDir,
        tokio::runtime::Runtime,
        crate::shell::runtime_data::RuntimeProjectData,
        ProjectId,
    ) {
        let root = tempfile::tempdir().expect("test data directory");
        let executor = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .expect("test runtime executor");
        let runtime = hull_runtime::Runtime::new(
            hull_runtime::Store::open(root.path().join("hull.sqlite")).expect("test store"),
            root.path().join("artifacts"),
            vec![],
            vec![],
        )
        .expect("test runtime");
        let project = ProjectId::new();
        let data = crate::shell::runtime_data::RuntimeProjectData::for_test(
            runtime,
            executor.handle().clone(),
            project,
            "Voice monitor focus test",
        );
        (root, executor, data, project)
    }

    #[gpui::test]
    fn recording_continues_after_the_app_loses_focus(test_cx: &mut gpui::TestAppContext) {
        test_cx.update(gpui_kit::init);
        test_cx.update(|cx| cx.set_global(KeymapState::default()));
        let (_root, _executor, data, project) = voice_monitor_test_data();
        let session = VoiceSessionId::new();
        let attempt = 1;
        let (harness, window) = test_cx.add_window_view(|window, cx| {
            let shell = cx.new(|cx| {
                AppShell::new(
                    window,
                    cx,
                    crate::launch::AppLaunch {
                        data_dir: None,
                        fixture: Some(crate::fixtures::fixture_snapshot(
                            crate::fixtures::AppScreen::NoSeats,
                        )),
                        provider_usage_fixture: None,
                        capture_decision: None,
                        capture_answered: false,
                        capture_retry_proposal: false,
                    },
                )
            });
            let shell_ref = shell.downgrade();
            let composer = cx.new(|cx| {
                let mut composer =
                    NewWorkComposer::new_closed_for_test(data.clone(), shell_ref, window, cx);
                composer.voice_attempt = attempt;
                composer.voice_context = Some(VoiceContext {
                    attempt,
                    target: VoiceTarget::new_work(
                        project,
                        None,
                        composer.voice_target_id,
                        composer.draft_revision,
                    ),
                    cancellation: VoiceCancellation::new(),
                    selection: 0..0,
                    previous_text: String::new(),
                });
                composer.voice_state = VoiceState::Recording {
                    session,
                    started: Instant::now(),
                };
                NewWorkComposer::start_voice_monitor(attempt, session, composer.window_handle, cx);
                composer
            });
            VoiceMonitorHarness { composer }
        });

        window.deactivate_window();
        window
            .executor()
            .advance_clock(MONITOR_INTERVAL + Duration::from_millis(1));
        window.update(|_, cx| {
            let harness = harness.read(cx);
            assert!(matches!(
                harness.composer.read(cx).voice_state,
                VoiceState::Recording { session: active, .. } if active == session
            ));
        });
    }

    #[gpui::test]
    async fn voice_monitor_timer_runs_on_the_gpui_executor(test_cx: &mut gpui::TestAppContext) {
        wait_for_monitor_interval(&test_cx.background_executor).await;
    }

    #[test]
    fn discarding_an_edited_transcript_keeps_all_composer_text() {
        let previous = "Keep this opening";
        let inserted = "Keep this opening, dictated words";
        let current = "Keep this opening, dictated words and later typed text";

        assert_eq!(
            voice_draft_restore_text(previous, inserted, current, true),
            None
        );
    }

    #[test]
    fn discarding_an_unchanged_transcript_restores_previous_text() {
        let previous = "Keep this opening";
        let inserted = "Keep this opening, dictated words";

        assert_eq!(
            voice_draft_restore_text(previous, inserted, inserted, false),
            Some(previous.to_owned())
        );
    }
}
