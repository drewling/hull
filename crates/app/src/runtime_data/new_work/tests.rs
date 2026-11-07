use super::*;

#[test]
fn unavailable_model_route_blocks_explicit_run_now_but_not_auto_or_routines() {
    assert_eq!(
        unavailable_model_send_blocker(ModelChipState::Unavailable, false, true),
        Some(MODEL_ROUTE_UNAVAILABLE_MESSAGE)
    );
    assert_eq!(
        unavailable_model_send_blocker(ModelChipState::Unavailable, false, false),
        None
    );
    assert_eq!(
        unavailable_model_send_blocker(ModelChipState::Unavailable, true, true),
        None
    );
    assert_eq!(
        unavailable_model_send_blocker(ModelChipState::Ready, false, true),
        None
    );
    assert_eq!(
        unavailable_model_send_blocker(ModelChipState::Loading, false, true),
        None
    );
}

#[gpui::test]
fn example_fills_the_selected_project_draft(test_cx: &mut gpui::TestAppContext) {
    test_cx.update(gpui_kit::init);
    let (_root, _executor, data) = close_test_data();
    let project = data.project();
    let (harness, window) = close_test_harness(test_cx, &data);
    let composer = window.update(|_, cx| harness.read(cx).composer.clone());

    window.update(|window, cx| {
        composer.update(cx, |composer, cx| {
            composer.status.selected_project = Some(project);
            composer.fill_example("Fix a bug", window, cx);
            assert_eq!(composer.editor.read(cx).value(), "Fix a bug");
            let draft = composer.drafts.get(&project).expect("selected draft");
            assert_eq!(draft.ask, "Fix a bug");
            assert!(draft.command_instruction.is_none());
            assert!(!composer.status.submitting);
        });
    });
}

pub(super) struct ComposerCloseHarness {
    shell: Entity<AppShell>,
    pub(super) composer: Entity<NewWorkComposer>,
}

impl Render for ComposerCloseHarness {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .child(self.shell.clone())
            .child(self.composer.clone())
    }
}

pub(super) fn close_test_data() -> (
    tempfile::TempDir,
    tokio::runtime::Runtime,
    RuntimeProjectData,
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
    let data =
        RuntimeProjectData::for_test(runtime, executor.handle().clone(), project, "Focus test");
    (root, executor, data)
}

pub(super) fn close_test_harness<'a>(
    test_cx: &'a mut gpui::TestAppContext,
    data: &RuntimeProjectData,
) -> (
    Entity<ComposerCloseHarness>,
    &'a mut gpui::VisualTestContext,
) {
    test_cx.add_window_view(|window, cx| {
        let shell = cx.new(|cx| {
            AppShell::new(
                window,
                cx,
                crate::launch::AppLaunch {
                    data_dir: None,
                    fixture: Some(crate::fixtures::fixture_snapshot(
                        crate::fixtures::AppScreen::NoSeats,
                    )),
                },
            )
        });
        let shell_ref = shell.downgrade();
        let composer = cx.new(|cx| {
            let mut composer =
                NewWorkComposer::new_closed_for_test(data.clone(), shell_ref, window, cx);
            composer.open = true;
            composer.focus_editor(window, cx);
            composer
        });
        ComposerCloseHarness { shell, composer }
    })
}

#[gpui::test]
fn escape_closes_composer_and_restores_shell_focus(test_cx: &mut gpui::TestAppContext) {
    test_cx.update(gpui_kit::init);
    test_cx.update(|cx| cx.set_global(KeymapState::default()));
    let (_root, _executor, data) = close_test_data();
    let (harness, window) = close_test_harness(test_cx, &data);

    window.simulate_keystrokes("escape");

    window.update(|window, cx| {
        let harness = harness.read(cx);
        assert!(!harness.composer.read(cx).is_open());
        assert!(
            harness
                .shell
                .read(cx)
                .focus_handle
                .contains_focused(window, cx)
        );
    });
}

#[test]
#[cfg(target_os = "macos")]
fn simulated_dictate_shortcut_does_not_dispatch_new_work_capture() {
    crate::voice_controls::run_capture_fixture_child(
        "shell::runtime_data::bootstrap::new_work::tests::simulated_dictate_shortcut_child",
        "ready",
    );
}

#[gpui::test]
#[ignore = "subprocess helper isolates the process-global voice preview fixture"]
#[cfg(target_os = "macos")]
fn simulated_dictate_shortcut_child(test_cx: &mut gpui::TestAppContext) {
    use hull_runtime::{Runtime, Store};

    test_cx.executor().allow_parking();
    test_cx.update(gpui_kit::init);
    test_cx.update(|cx| {
        cx.set_global(KeymapState::default());
        cx.set_global(crate::voice_preferences::VoicePreferences {
            hold_to_talk: false,
        });
    });
    let root = tempfile::tempdir().expect("voice keyboard test directory");
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("voice keyboard test executor");
    let project = ProjectId::new();
    let runtime = Runtime::new(
        Store::open(root.path().join("hull.sqlite")).expect("voice keyboard test store"),
        root.path().join("artifacts"),
        vec![],
        vec![],
    )
    .expect("voice keyboard test runtime");
    assert!(!runtime.voice_model_assets_present().unwrap());
    let data = RuntimeProjectData::for_test(
        runtime,
        executor.handle().clone(),
        project,
        "Keyboard preview test",
    );
    let (harness, window) = close_test_harness(test_cx, &data);
    let composer = window.update(|_, cx| harness.read(cx).composer.clone());
    window.update(|window, cx| {
        composer.update(cx, |composer, cx| {
            composer.open_for_project(project, "Keyboard preview test", window, cx);
        });
    });

    window.simulate_keystrokes("cmd-shift-d");
    window.run_until_parked();
    window.update(|_, cx| {
        let composer = harness.read(cx).composer.read(cx);
        assert!(
            composer.voice.attempt > 0,
            "Dictate shortcut reached New Work"
        );
        assert!(matches!(composer.voice.state, VoiceState::Idle));
        assert!(composer.voice.context.is_none());
    });
}

#[gpui::test]
fn model_picker_retry_reopens_picker_without_submitting_work(test_cx: &mut gpui::TestAppContext) {
    test_cx.update(gpui_kit::init);
    test_cx.update(|cx| cx.set_global(KeymapState::default()));
    let (_root, _executor, data) = close_test_data();
    let (harness, window) = close_test_harness(test_cx, &data);

    let composer = window.update(|_, cx| harness.read(cx).composer.clone());
    window.update(|_, cx| {
        let picker = composer.read(cx).model_picker.clone();
        picker.update(cx, |picker, cx| {
            picker.error = Some("Could not load the saved model selection. Try again.".to_owned());
            cx.notify();
        });
    });
    window.update(|window, cx| window.draw(cx).clear(cx));
    let retry = window
        .debug_bounds("composer-retry")
        .expect("picker error exposes a Retry button");
    window.simulate_click(retry.center(), gpui::Modifiers::default());
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
    });

    window.update(|window, cx| {
        let composer = composer.read(cx);
        assert!(composer.model_picker.read(cx).open);
        assert!(composer.status.pending.is_none());
        let menu = composer
            .model_picker
            .read(cx)
            .menu
            .borrow()
            .clone()
            .expect("Retry reopens the model menu");
        assert!(menu.focus_handle(cx).is_focused(window));
    });
}

#[gpui::test]
fn tab_traverses_composer_controls_and_escape_restores_shell_focus(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.update(gpui_kit::init);
    test_cx.update(|cx| cx.set_global(KeymapState::default()));
    let (_root, _executor, data) = close_test_data();
    let (harness, window) = close_test_harness(test_cx, &data);
    window.update(|window, cx| window.draw(cx).clear(cx));
    let (routine_focus, project_focus, seat_focus, model_focus, voice_focus, close_focus) = window
        .update(|_, cx| {
            let composer = harness.read(cx).composer.clone();
            let composer = composer.read(cx);
            (
                composer.routine_focus.clone(),
                composer.focus_handles.project.clone(),
                composer.focus_handles.seat.clone(),
                composer.focus_handles.model.clone(),
                composer.focus_handles.voice.clone(),
                composer.focus_handles.close.clone(),
            )
        });

    window.simulate_input("hi");
    window.update(|_, cx| {
        let composer = harness.read(cx).composer.read(cx);
        assert!(
            composer.presentation().send_disabled_reason.is_some(),
            "the test fixture has no default route, so Send should be disabled"
        );
    });
    window.simulate_keystrokes("tab");
    window.update(|window, cx| {
        assert_eq!(window.focused(cx).as_ref(), Some(&routine_focus));
    });

    window.simulate_keystrokes("tab");
    window.update(|window, cx| {
        assert_eq!(window.focused(cx).as_ref(), Some(&project_focus));
    });

    window.simulate_keystrokes("tab");
    window.update(|window, cx| {
        assert_eq!(window.focused(cx).as_ref(), Some(&seat_focus));
    });

    window.simulate_keystrokes("tab");
    window.update(|window, cx| {
        assert_eq!(window.focused(cx).as_ref(), Some(&model_focus));
    });

    window.simulate_keystrokes("tab");
    window.update(|window, cx| {
        assert_eq!(window.focused(cx).as_ref(), Some(&voice_focus));
    });

    window.simulate_keystrokes("tab");
    window.update(|window, cx| {
        assert_eq!(
            window.focused(cx).as_ref(),
            Some(&close_focus),
            "Tab skips disabled Send and wraps from Voice to Close"
        );
    });

    window.simulate_keystrokes("shift-tab");
    window.update(|window, cx| {
        assert_eq!(
            window.focused(cx).as_ref(),
            Some(&voice_focus),
            "Shift+Tab from Close returns focus to Voice"
        );
    });

    window.simulate_keystrokes("escape");
    window.update(|window, cx| {
        let harness = harness.read(cx);
        assert!(!harness.composer.read(cx).is_open());
        assert!(
            harness
                .shell
                .read(cx)
                .focus_handle
                .contains_focused(window, cx)
        );
    });
}

#[gpui::test]
fn tab_on_an_empty_draft_moves_to_routine_without_inserting_indentation(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.update(gpui_kit::init);
    test_cx.update(|cx| cx.set_global(KeymapState::default()));
    let (_root, _executor, data) = close_test_data();
    let (harness, window) = close_test_harness(test_cx, &data);
    window.update(|window, cx| window.draw(cx).clear(cx));
    let (editor, routine_focus) = window.update(|_, cx| {
        let composer = harness.read(cx).composer.clone();
        let composer = composer.read(cx);
        (composer.editor.clone(), composer.routine_focus.clone())
    });

    window.simulate_keystrokes("tab");

    window.update(|window, cx| {
        assert!(
            editor.read(cx).value().is_empty(),
            "Tab must not indent the draft"
        );
        assert_eq!(window.focused(cx).as_ref(), Some(&routine_focus));
    });
}

#[gpui::test]
fn routine_toggle_space_preserves_the_prompt_and_toggles_mode(test_cx: &mut gpui::TestAppContext) {
    test_cx.update(gpui_kit::init);
    test_cx.update(|cx| cx.set_global(KeymapState::default()));
    let (_root, _executor, data) = close_test_data();
    let project = data.project();
    let (harness, window) = close_test_harness(test_cx, &data);

    window.update(|window, cx| {
        let composer = harness.read(cx).composer.clone();
        composer.update(cx, |composer, cx| {
            composer.status.selected_project = Some(project);
            composer.status.projects_loaded = true;
            let draft = composer.drafts.entry(project).or_insert_with(|| WorkDraft {
                project: Some(project),
                ..WorkDraft::default()
            });
            draft.ask = "Review support tickets monthly".to_owned();
            composer.editor.update(cx, |editor, cx| {
                editor.set_value("Review support tickets monthly".to_owned(), window, cx);
            });
            composer.focus_editor(window, cx);
        });
    });

    window.update(|_, cx| {
        let composer = harness.read(cx).composer.read(cx);
        let draft = composer.drafts.get(&project).expect("project draft exists");
        assert!(!draft.routine_intent);
    });

    window.simulate_keystrokes("tab");
    window.simulate_keystrokes("space");

    window.update(|_, cx| {
        let composer = harness.read(cx).composer.read(cx);
        let draft = composer.drafts.get(&project).expect("project draft exists");
        assert_eq!(draft.ask, "Review support tickets monthly");
        assert!(draft.routine_intent);
    });
}

#[gpui::test]
fn shift_tab_from_the_textarea_moves_to_close_when_send_is_disabled(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.update(gpui_kit::init);
    test_cx.update(|cx| cx.set_global(KeymapState::default()));
    let (_root, _executor, data) = close_test_data();
    let (harness, window) = close_test_harness(test_cx, &data);
    window.update(|window, cx| window.draw(cx).clear(cx));
    let (editor_focus, close_focus) = window.update(|_, cx| {
        let composer = harness.read(cx).composer.clone();
        let composer = composer.read(cx);
        (
            composer.editor.read(cx).focus_handle(cx),
            composer.focus_handles.close.clone(),
        )
    });
    window.simulate_input("hi");
    window.update(|_, cx| {
        let composer = harness.read(cx).composer.read(cx);
        assert!(
            composer.presentation().send_disabled_reason.is_some(),
            "the test fixture has no default route, so Send should be disabled"
        );
    });
    window.simulate_keystrokes("shift-tab");
    window.update(|window, cx| {
        assert_eq!(window.focused(cx).as_ref(), Some(&close_focus));
        assert!(!editor_focus.contains_focused(window, cx));
    });
}

#[gpui::test]
fn start_work_uses_the_custom_binding_instead_of_the_old_default(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.update(gpui_kit::init);
    let keymap_dir = tempfile::tempdir().expect("isolated keymap directory");
    let mut keymap = KeymapState::with_path(keymap_dir.path().join("keymap.json"));
    keymap
        .set(ActionId::StartWork, Some("ctrl-enter".to_owned()))
        .expect("bind Start work to Control-Enter");
    let (_root, _executor, data) = close_test_data();
    let (harness, window) = close_test_harness(test_cx, &data);
    window.update(|window, cx| {
        cx.set_global(keymap);
        let composer = harness.read(cx).composer.clone();
        composer.update(cx, |composer, cx| composer.focus_editor(window, cx));
        assert!(
            composer
                .read(cx)
                .editor
                .read(cx)
                .focus_handle(cx)
                .contains_focused(window, cx)
        );
    });

    window.simulate_keystrokes("cmd-enter");
    window.update(|_, cx| {
        assert!(!harness.read(cx).composer.read(cx).submit_attempted);
    });

    window.simulate_keystrokes("ctrl-enter");
    window.update(|_, cx| {
        let composer = harness.read(cx).composer.read(cx);
        assert!(composer.submit_attempted);
        assert_eq!(
            composer.status.error.as_deref(),
            Some("Choose a project before starting work.")
        );
    });
}

#[gpui::test]
fn unbinding_start_work_disables_the_old_default_chord(test_cx: &mut gpui::TestAppContext) {
    test_cx.update(gpui_kit::init);
    let keymap_dir = tempfile::tempdir().expect("isolated keymap directory");
    let mut keymap = KeymapState::with_path(keymap_dir.path().join("keymap.json"));
    keymap
        .set(ActionId::StartWork, None)
        .expect("unbind Start work");
    let (_root, _executor, data) = close_test_data();
    let (harness, window) = close_test_harness(test_cx, &data);
    window.update(|window, cx| {
        cx.set_global(keymap);
        let composer = harness.read(cx).composer.clone();
        composer.update(cx, |composer, cx| composer.focus_editor(window, cx));
        assert!(
            composer
                .read(cx)
                .editor
                .read(cx)
                .focus_handle(cx)
                .contains_focused(window, cx)
        );
    });

    window.simulate_keystrokes("cmd-enter");

    window.update(|_, cx| {
        assert!(!harness.read(cx).composer.read(cx).submit_attempted);
    });
}

#[gpui::test]
fn successful_submit_completion_restores_shell_focus(test_cx: &mut gpui::TestAppContext) {
    test_cx.update(gpui_kit::init);
    let (_root, _executor, data) = close_test_data();
    let (harness, window) = close_test_harness(test_cx, &data);

    window.update(|window, cx| {
        let composer = harness.read(cx).composer.clone();
        composer.update(cx, |composer, cx| {
            let task = TaskId::new();
            let (provisional_tx, provisional) = tokio::sync::broadcast::channel(1);
            drop(provisional_tx);
            let (_completion_tx, completion) = tokio::sync::oneshot::channel();
            composer.complete_start(
                Ok(WorkStartOutcome::Started(StartedRun {
                    project: ProjectId::new(),
                    task,
                    owner: SeatId::new(),
                    run: RunId::new(),
                    attempt: AttemptId::new(),
                    tool_activity: None,
                    provisional,
                    completion,
                })),
                ProjectId::new(),
                task,
                "Focus test".to_owned(),
                window,
                cx,
            );
        });
        let harness = harness.read(cx);
        assert!(!harness.composer.read(cx).is_open());
        assert!(
            harness
                .shell
                .read(cx)
                .focus_handle
                .contains_focused(window, cx)
        );
    });
}

#[gpui::test]
fn clicking_outside_composer_closes_it_and_restores_shell_focus(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.update(gpui_kit::init);
    let (_root, _executor, data) = close_test_data();
    let (harness, window) = close_test_harness(test_cx, &data);

    window.simulate_click(gpui::point(px(12.), px(700.)), gpui::Modifiers::default());

    window.update(|window, cx| {
        let harness = harness.read(cx);
        assert!(!harness.composer.read(cx).is_open());
        assert!(
            harness
                .shell
                .read(cx)
                .focus_handle
                .contains_focused(window, cx)
        );
    });
}

fn visible_error_after_attempt(
    attempted: bool,
    status_error: Option<String>,
    validation: Option<&str>,
    fallback: Option<String>,
) -> Option<String> {
    if !attempted {
        return None;
    }
    status_error
        .or_else(|| validation.map(str::to_owned))
        .or(fallback)
}

#[test]
fn composer_requires_a_project_and_nonempty_work_description() {
    let mut draft = WorkDraft::default();
    assert_eq!(
        draft.validation_reason(true, false),
        Some("Choose a project to continue")
    );
    draft.project = Some(ProjectId::new());
    assert_eq!(
        draft.validation_reason(true, true),
        Some("Add a short description of the work")
    );
    assert_eq!(draft.visible_validation_reason(true, true, false), None);
    assert_eq!(
        draft.visible_validation_reason(true, true, true),
        Some("Add a short description of the work")
    );
    draft.ask = "Ship the feature".into();
    assert_eq!(draft.validation_reason(true, true), None);
}

#[test]
fn seat_unavailable_message_waits_until_start_is_attempted() {
    let unavailable = Some("No available seat. Choose a seat or try again later.".to_owned());
    assert_eq!(
        visible_error_after_attempt(false, None, None, unavailable.clone()),
        None
    );
    assert_eq!(
        visible_error_after_attempt(true, None, None, unavailable.clone()),
        unavailable
    );
}

#[test]
fn work_input_preserves_plain_text_and_bounds_title() {
    let ask = format!("{}\nsecond line", "a".repeat(120));
    let draft = WorkDraft {
        project: Some(ProjectId::new()),
        ask: ask.clone(),
        seat: None,
        command_instruction: None,
        ..WorkDraft::default()
    };
    let input = work_input(&draft, SeatId::new()).unwrap();
    assert_eq!(input.outcome, ask);
    assert_eq!(input.title.chars().count(), MAX_TITLE_CHARS + 1);
    assert!(input.title.ends_with('…'));
    assert_eq!(input.scope.mission(), None);
}

#[test]
fn prompt_command_work_keeps_expansion_and_original_message_as_separate_layers() {
    let draft = WorkDraft {
        project: Some(ProjectId::new()),
        ask: "/review src/main.rs".to_owned(),
        command_instruction: Some(
            "<hull-command name=\"/review\" source=\"project\">Review this file</hull-command>"
                .to_owned(),
        ),
        ..WorkDraft::default()
    };

    let plan = work_start_plan(&draft, SeatId::new()).expect("nonempty prompt creates plan");
    let content = plan.authored_message.content();
    assert_eq!(content.len(), 2);
    assert!(matches!(
        &content[0],
        ContentBlock::Text { text } if text.contains("Review this file")
    ));
    assert!(matches!(
        &content[1],
        ContentBlock::Text { text } if text == "/review src/main.rs"
    ));
}

#[gpui::test]
fn default_start_work_binding_submits_while_plain_enter_inserts_a_newline(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.update(gpui_kit::init);
    let (_root, _executor, data) = close_test_data();
    let (harness, window) = close_test_harness(test_cx, &data);
    window.update(|window, cx| {
        cx.set_global(KeymapState::default());
        let composer = harness.read(cx).composer.clone();
        composer.update(cx, |composer, cx| composer.focus_editor(window, cx));
        assert!(
            composer
                .read(cx)
                .editor
                .read(cx)
                .focus_handle(cx)
                .contains_focused(window, cx)
        );
    });

    window.simulate_keystrokes("enter");
    window.update(|_, cx| {
        let composer = harness.read(cx).composer.read(cx);
        assert_eq!(composer.editor.read(cx).value(), "\n");
        assert!(!composer.submit_attempted);
    });

    window.simulate_keystrokes("cmd-enter");
    window.update(|_, cx| {
        let composer = harness.read(cx).composer.read(cx);
        assert!(composer.submit_attempted);
        assert_eq!(
            composer.status.error.as_deref(),
            Some("Choose a project before starting work.")
        );
    });
}
