use std::rc::Rc;

use gpui::{AnyWindowHandle, Context};
use gpui_component::input::TextareaState;
use hull_core::VoiceTarget;

use super::NewWorkComposer;
use crate::{
    shell::runtime_data::RuntimeProjectData,
    voice_capture::{VoiceCapture, VoiceHost, VoiceState},
    voice_controls::VoiceControlState,
};

pub(super) fn hold_press_handler(
    cx: &mut Context<NewWorkComposer>,
) -> crate::composer_pill::Listener {
    Rc::new(cx.listener(|this, _, _, cx| this.hold_press(cx)))
}

pub(super) fn hold_release_handler(
    cx: &mut Context<NewWorkComposer>,
) -> crate::composer_pill::Listener {
    Rc::new(cx.listener(|this, _, _, cx| this.hold_button_release(cx)))
}

impl VoiceHost for NewWorkComposer {
    const VOICE_DRAFT: &'static str = "typed text";
    const VOICE_NOUN: &'static str = "composer";

    fn voice(&self) -> &VoiceCapture {
        &self.voice
    }
    fn voice_mut(&mut self) -> &mut VoiceCapture {
        &mut self.voice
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

    fn prepare_voice(&mut self, cx: &mut Context<Self>) -> Option<VoiceTarget> {
        self.status.routine_notice = None;
        let Some(project) = self.status.selected_project else {
            self.status.error = Some("Choose a project before recording.".to_owned());
            self.voice.state = VoiceState::Failed;
            cx.notify();
            return None;
        };
        self.status.error = None;
        Some(VoiceTarget::NewWork {
            project,
            seat: self.drafts.get(&project).and_then(|draft| draft.seat),
            target: self.voice_target_id,
            draft_revision: self.draft_revision,
        })
    }

    fn voice_target_matches(&self, target: &VoiceTarget) -> bool {
        let project = self.status.selected_project;
        Some(target.project()) == project
            && target.seat()
                == project.and_then(|project| self.drafts.get(&project).and_then(|d| d.seat))
            && target.draft_revision() == self.draft_revision
            && target.target_id() == self.voice_target_id
    }

    fn set_voice_message(&mut self, message: Option<String>) {
        self.status.error = message;
    }

    fn voice_inserted(&mut self, _text: &str, reached_limit: bool, _cx: &mut Context<Self>) {
        if reached_limit {
            self.status.routine_notice = Some(crate::voice_controls::duration_limit_notice());
        }
    }
}

impl NewWorkComposer {
    pub(super) fn voice_control_presentation(&self) -> (VoiceControlState, Option<String>) {
        let holding = self.voice.hold_holding();
        if let VoiceState::Recording { started, .. } = self.voice.state {
            return (
                VoiceControlState::Recording,
                Some(format!(
                    "Recording {}",
                    crate::voice_controls::format_recording_elapsed(started.elapsed())
                )),
            );
        }
        if let Some(live) = self.voice.state.live_presentation(holding) {
            return live;
        }
        match self.voice.state {
            VoiceState::Draft => (
                if self.voice.draft_edited {
                    VoiceControlState::DraftEdited
                } else {
                    VoiceControlState::Draft
                },
                Some(if self.voice.draft_edited {
                    "Edited transcript text will be kept. Run remains a separate action.".to_owned()
                } else {
                    "Voice draft · editable. Run remains a separate action.".to_owned()
                }),
            ),
            VoiceState::Failed => (VoiceControlState::Failed, self.status.error.clone()),
            _ => (VoiceControlState::Ready, None),
        }
    }

    pub(super) fn invalidate_voice_for_text_change(&mut self, cx: &mut Context<Self>) {
        if self.voice.state.is_active() {
            self.cancel_voice_capture(cx);
            self.status.error = Some(
                "Recording was cancelled because the composer text changed. Record again when ready.".to_owned(),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{keymap::KeymapState, shell::AppShell};
    use gpui::{AppContext, Window};
    use gpui::{ParentElement, Render, div};
    use hull_core::ProjectId;
    use hull_core::{VoiceCancellation, VoiceSessionId};
    use std::time::{Duration, Instant};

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
                        capture_decision: None,
                        capture_answered: false,
                    },
                )
            });
            let shell_ref = shell.downgrade();
            let composer = cx.new(|cx| {
                let mut composer =
                    NewWorkComposer::new_closed_for_test(data.clone(), shell_ref, window, cx);
                composer.voice.attempt = attempt;
                composer.voice.context = Some(crate::voice_capture::VoiceContext {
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
                composer.voice.state = VoiceState::Recording {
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
            .advance_clock(crate::voice_capture::MONITOR_INTERVAL + Duration::from_millis(1));
        window.update(|_, cx| {
            let harness = harness.read(cx);
            assert!(matches!(
                harness.composer.read(cx).voice.state,
                VoiceState::Recording { session: active, .. } if active == session
            ));
        });
    }

    #[gpui::test]
    fn escape_stops_recording_without_discarding_partial_text(test_cx: &mut gpui::TestAppContext) {
        test_cx.executor().allow_parking();
        test_cx.update(gpui_kit::init);
        test_cx.update(|cx| cx.set_global(KeymapState::default()));
        let (_root, _executor, data, project) = voice_monitor_test_data();
        let session = VoiceSessionId::new();
        let partial_text = "partial transcript";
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
                        capture_decision: None,
                        capture_answered: false,
                    },
                )
            });
            let shell_ref = shell.downgrade();
            let composer = cx.new(|cx| {
                let mut composer =
                    NewWorkComposer::new_closed_for_test(data.clone(), shell_ref, window, cx);
                composer.open = true;
                composer.status.selected_project = Some(project);
                composer.voice.attempt = 1;
                composer.voice.context = Some(crate::voice_capture::VoiceContext {
                    attempt: 1,
                    target: VoiceTarget::new_work(
                        project,
                        None,
                        composer.voice_target_id,
                        composer.draft_revision,
                    ),
                    cancellation: VoiceCancellation::new(),
                    selection: 0..0,
                    previous_text: partial_text.to_owned(),
                });
                composer.voice.state = VoiceState::Recording {
                    session,
                    started: Instant::now(),
                };
                composer.editor.update(cx, |editor, cx| {
                    editor.set_value(partial_text.to_owned(), window, cx);
                });
                composer.focus_editor(window, cx);
                composer
            });
            VoiceMonitorHarness { composer }
        });

        window.simulate_keystrokes("escape");

        window.update(|_, cx| {
            let composer = harness.read(cx).composer.read(cx);
            assert!(composer.is_open());
            assert!(matches!(
                &composer.voice.state,
                VoiceState::Transcribing { .. } | VoiceState::Failed
            ));
            assert_eq!(composer.editor.read(cx).value(), partial_text);
        });
    }
}
