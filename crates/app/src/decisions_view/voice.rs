use std::{rc::Rc, time::Instant};

use gpui::{AnyWindowHandle, Context, Window, div, prelude::*};
use gpui_component::input::TextareaState;
use hull_core::{DraftRevision, VoiceTarget, VoiceTargetId};

use super::DecisionsView;
use crate::{
    composer_pill::Listener,
    keymap::{ActionId, KeymapState},
    shell::runtime_data::RuntimeProjectData,
    theme::Theme,
    voice_capture::{VoiceCapture, VoiceHost, VoiceState},
    voice_controls::{VoiceControlHandlers, VoiceControlState, render_voice_controls},
};

pub(super) struct InboxVoice {
    pub(super) capture: VoiceCapture,
    pub(super) target_id: VoiceTargetId,
    pub(super) revision: DraftRevision,
    pub(super) dictate_pending: bool,
    pub(super) dictate_hold_active: bool,
    pub(super) dictate_generation: u64,
}

impl Default for InboxVoice {
    fn default() -> Self {
        Self {
            capture: VoiceCapture::default(),
            target_id: VoiceTargetId::new(),
            revision: DraftRevision::default(),
            dictate_pending: false,
            dictate_hold_active: false,
            dictate_generation: 0,
        }
    }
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
        self.toggle_voice_capture(cx);
    }

    fn answer_voice_control_status(&self) -> (VoiceControlState, Option<String>) {
        let holding = self.inbox_voice.dictate_hold_active;
        self.inbox_voice
            .capture
            .state
            .live_presentation(holding)
            .unwrap_or(
                if matches!(self.inbox_voice.capture.state, VoiceState::Failed) {
                    (VoiceControlState::Failed, None)
                } else {
                    (VoiceControlState::Ready, None)
                },
            )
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
        self.begin_voice_capture(cx);
    }

    pub(super) fn stop_answer_recording(&mut self, cx: &mut Context<Self>) {
        self.stop_voice_capture(cx);
    }

    pub(super) fn cancel_answer_recording(&mut self, cx: &mut Context<Self>) {
        if self.inbox_voice.capture.context.is_some() {
            self.cancel_voice_capture(cx);
        }
    }

    pub(super) fn invalidate_answer_voice(&mut self, cx: &mut Context<Self>) {
        if matches!(self.inbox_voice.capture.state, VoiceState::CancellingStart) {
            self.advance_voice_revision();
            return;
        }
        if self.inbox_voice.capture.state.is_active() {
            self.cancel_answer_recording(cx);
            if !matches!(self.inbox_voice.capture.state, VoiceState::CancellingStart) {
                self.inbox_voice.capture.state = VoiceState::Failed;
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
}

impl VoiceHost for DecisionsView {
    const VOICE_DRAFT: &'static str = "answer draft";
    const VOICE_NOUN: &'static str = "answer";

    fn voice(&self) -> &VoiceCapture {
        &self.inbox_voice.capture
    }
    fn voice_mut(&mut self) -> &mut VoiceCapture {
        &mut self.inbox_voice.capture
    }
    fn voice_data(&self) -> &RuntimeProjectData {
        &self.data
    }
    fn voice_window(&self) -> AnyWindowHandle {
        self.window_handle
    }
    fn voice_editor(&self) -> &gpui::Entity<TextareaState> {
        &self.editor
    }

    /// An inserted draft does not block recording again.
    fn voice_control_state(&self) -> VoiceControlState {
        match self.inbox_voice.capture.state {
            VoiceState::Draft => VoiceControlState::Ready,
            state => state.control_state(),
        }
    }

    fn prepare_voice(&mut self, _cx: &mut Context<Self>) -> Option<VoiceTarget> {
        let snapshot = self.state.selected()?;
        if !self.state.can_answer() || self.editor_decision != Some(snapshot.request.id) {
            return None;
        }
        Some(VoiceTarget::decision_answer(
            snapshot.request.scope.project(),
            None,
            None,
            self.inbox_voice.target_id,
            self.inbox_voice.revision,
            snapshot.request.id,
            snapshot.request.revision,
        ))
    }

    fn voice_target_matches(&self, target: &VoiceTarget) -> bool {
        let pin = target.decision();
        self.state.can_answer()
            && pin.is_some_and(|(id, revision)| {
                self.state.selected().is_some_and(|snapshot| {
                    snapshot.request.id == id && snapshot.request.revision == revision
                })
            })
            && self.editor_decision == pin.map(|(id, _)| id)
            && self.inbox_voice.target_id == target.target_id()
            && self.inbox_voice.revision == target.draft_revision()
    }

    fn set_voice_message(&mut self, message: Option<String>) {
        self.state.answer_status = message;
    }

    fn voice_inserted(&mut self, text: &str, reached_limit: bool, _cx: &mut Context<Self>) {
        text.clone_into(&mut self.state.draft);
        self.state.answer_status =
            Some("Transcript added to the editable answer. Review it before answering.".to_owned());
        if reached_limit {
            self.notices.confirm_action(
                crate::voice_controls::duration_limit_notice(),
                Instant::now(),
            );
        }
    }

    fn voice_stopped(&mut self) {
        self.inbox_voice.dictate_hold_active = false;
    }

    fn voice_cancelled(&mut self) {
        self.state.answer_status =
            Some("Recording cancelled. Your answer draft is unchanged.".to_owned());
    }
}

#[cfg(test)]
mod tests {
    use super::VoiceHost;
    use crate::voice_capture::{VoiceContext, VoiceState};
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
            self.inbox_voice.capture.context = Some(VoiceContext {
                attempt: 1_000,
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
            self.inbox_voice.capture.state = if recording {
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
                view.inbox_voice.capture.state = VoiceState::Idle;
                view.inbox_voice.capture.context = None;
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
                view.inbox_voice.capture.state,
                view.inbox_voice.capture.context.is_none(),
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
                let old_attempt = 1_001;
                let old_session = VoiceSessionId::new();
                view.inbox_voice.capture.context = Some(VoiceContext {
                    attempt: old_attempt,
                    target: target.clone(),
                    cancellation: VoiceCancellation::new(),
                    selection: 7..13,
                    previous_text: previous_text.clone(),
                });
                view.inbox_voice.target_id = target_id;
                view.inbox_voice.revision = revision;
                view.inbox_voice.capture.state = VoiceState::Transcribing {
                    session: old_session,
                };

                let window_handle = view.window_handle;
                cx.spawn(async move |this, cx| {
                    let Ok(result) = completion_rx.await else {
                        return;
                    };
                    let _ = cx.update_window(window_handle, |_, window, app| {
                        let _ = this.update(app, |this, app| {
                            this.finish_transcription(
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
                let new_attempt = 1_002;
                let new_session = VoiceSessionId::new();
                view.inbox_voice.capture.context = Some(VoiceContext {
                    attempt: new_attempt,
                    target: target.clone(),
                    cancellation: VoiceCancellation::new(),
                    selection: 7..13,
                    previous_text,
                });
                view.inbox_voice.capture.state = VoiceState::Transcribing {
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
                    .capture
                    .context
                    .as_ref()
                    .map(|context| context.attempt),
                view.inbox_voice.capture.state,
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
                view.finish_transcription(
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
                view.inbox_voice.capture.state,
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
}
