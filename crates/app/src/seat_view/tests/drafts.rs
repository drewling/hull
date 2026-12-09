use super::*;

#[gpui::test]
fn palette_command_preserves_draft_without_sending(test_cx: &mut gpui::TestAppContext) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let directory = TempDir::new().unwrap();
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let environment = executor.block_on(crate::runtime_data::test_support::test_shell_environment(
        directory.path(),
    ));
    let runtime = executor
        .block_on(hull_runtime::open_project_free_host_runtime(
            directory.path(),
            environment,
        ))
        .unwrap()
        .runtime;
    let project = hull_core::ProjectId::new();
    let seat_id = hull_core::SeatId::new();
    let target = SeatViewTarget {
        project: Some(project),
        seat: seat_id,
    };
    let data = crate::runtime_data::RuntimeProjectData::for_test_with_data_dir(
        runtime,
        executor.handle().clone(),
        project,
        "Draft proof",
        directory.path().to_path_buf(),
    );
    let mut seat = seat_view_with_route(Ok(None));
    seat.project = project;
    seat.seat = seat_id;
    let preferences = directory.path().join("preferences.json");
    let (view, window) = test_cx.add_window_view(|window, cx| {
        SeatView::new_with_draft_preferences_path(
            data.host_data(),
            target,
            Some((data.clone(), seat.clone())),
            preferences.clone(),
            window,
            cx,
        )
    });
    window.update(|window, cx| view.update(cx, |view, cx| view.focus_composer(window, cx)));
    window.simulate_input("existing draft");
    window.update(|window, cx| {
        let editor = view.read(cx).editor.clone();
        editor.update(cx, |editor, cx| {
            editor
                .replace_range_with_token(
                    0..8,
                    gpui_component::input::InlineToken::new("existing", "existing"),
                    window,
                    cx,
                )
                .unwrap();
        });
        let latest_run = view.read(cx).latest_submitted_run;
        view.update(cx, |view, cx| {
            view.composer_sending = true;
            assert!(!view.insert_palette_command("/review", window, cx));
            assert_eq!(view.editor.read(cx).value(), "existing draft");
            assert_eq!(view.editor.read(cx).tokens().len(), 1);
            view.composer_sending = false;
            assert!(view.insert_palette_command("/review", window, cx));
        });
        let view = view.read(cx);
        assert_eq!(view.editor.read(cx).value(), "/review\nexisting draft");
        assert_eq!(view.editor.read(cx).tokens().len(), 1);
        assert_eq!(view.editor.read(cx).tokens()[0].range(), 8..16);
        assert_eq!(view.latest_submitted_run, latest_run);
        assert!(view.pending_sent_drafts.is_empty());
        assert!(!view.composer_sending);
    });
}

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "a subprocess protects the owner HOME while exercising public view actions"
)]
async fn explicit_data_dir_never_reads_or_writes_home_drafts(test_cx: &mut gpui::TestAppContext) {
    const CHILD: &str = "HULL_TEST_ISOLATED_DRAFT_DATA";
    let Some(data_dir) = std::env::var_os(CHILD) else {
        let root = TempDir::new().unwrap();
        let home = root.path().join("home");
        let data = root.path().join("data");
        #[cfg(target_os = "macos")]
        let owner_config = home.join("Library/Application Support/Hull");
        #[cfg(windows)]
        let owner_config = home.join("Roaming/Hull");
        #[cfg(all(unix, not(target_os = "macos")))]
        let owner_config = home.join(".config/hull");
        let owner_preferences = owner_config.join("preferences.json");
        let owner_keymap = owner_config.join("keymap.json");
        std::fs::create_dir_all(owner_preferences.parent().unwrap()).unwrap();
        std::fs::create_dir_all(&data).unwrap();
        let sentinel = b"not valid json: must remain untouched";
        std::fs::write(&owner_preferences, sentinel).unwrap();
        std::fs::write(&owner_keymap, sentinel).unwrap();
        let mut child = std::process::Command::new(std::env::current_exe().unwrap());
        child
            .args([
                "--exact",
                "seat_view::tests::drafts::explicit_data_dir_never_reads_or_writes_home_drafts",
                "--nocapture",
            ])
            .env_clear()
            .env("HOME", &home)
            .env(CHILD, &data);
        #[cfg(unix)]
        child
            .env("TMPDIR", root.path())
            .env("PATH", "/usr/bin:/bin")
            .env("SHELL", "/bin/sh");
        #[cfg(windows)]
        {
            for name in ["SystemRoot", "ComSpec"] {
                if let Some(value) = std::env::var_os(name) {
                    child.env(name, value);
                }
            }
            child
                .env("USERPROFILE", &home)
                .env("APPDATA", home.join("Roaming"))
                .env("LOCALAPPDATA", home.join("Local"))
                .env("TEMP", root.path())
                .env("TMP", root.path());
        }
        let output = child.output().unwrap();
        assert!(
            output.status.success(),
            "isolated child failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(
            std::fs::read(owner_preferences).unwrap(),
            sentinel,
            "owner preferences must not be modified"
        );
        assert_eq!(
            std::fs::read(owner_keymap).unwrap(),
            sentinel,
            "owner keymap must not be modified"
        );
        assert_eq!(
            std::fs::read(data.join("keymap.json")).unwrap(),
            b"{}bad keymap",
            "unreadable scratch keymap is preserved"
        );
        assert_eq!(
            std::fs::read(data.join("preferences.json")).unwrap(),
            b"{}trailing corruption",
            "unreadable scratch preferences are preserved"
        );
        return;
    };
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let data_dir = std::path::PathBuf::from(data_dir);
    let mut keymap = crate::keymap::KeymapState::load(Some(&data_dir));
    assert!(
        keymap.file_error_line.is_none(),
        "scratch keymap must not read invalid owner keymap"
    );
    keymap
        .set(crate::keymap::ActionId::FindInChat, None)
        .unwrap();
    let scratch_keymap = data_dir.join("keymap.json");
    assert!(
        scratch_keymap.is_file(),
        "scratch data directory owns its keymap"
    );
    std::fs::write(&scratch_keymap, b"{}bad keymap").unwrap();
    let error = keymap
        .set(crate::keymap::ActionId::FindInChat, None)
        .unwrap_err();
    assert!(error.contains("left unchanged"));
    assert_eq!(std::fs::read(scratch_keymap).unwrap(), b"{}bad keymap");
    let mut host = crate::runtime_data::test_support::start_test_host(data_dir.clone()).unwrap();
    let data = host.data();
    let target = SeatViewTarget {
        project: None,
        seat: data.hull_seat_id(),
    };
    let (view, window) = super::add_rooted_seat(test_cx, |window, cx| {
        SeatView::new(data.clone(), target, None, window, cx).unwrap()
    });
    window
        .condition(&view, |view, _| matches!(view.current_run, Ok(None)))
        .await;
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert!(
            view.read(cx).composer_error.is_none(),
            "fresh scratch must not read invalid owner preferences"
        );
        view.update(cx, |view, cx| view.focus_composer(window, cx));
    });
    window.simulate_input("isolated draft");
    window.run_until_parked();
    let scratch = data_dir.join("preferences.json");
    assert!(
        std::fs::read_to_string(&scratch)
            .unwrap()
            .contains("isolated draft"),
        "scratch data directory owns its draft"
    );
    let mut voice = crate::voice_preferences::VoicePreferences::load(Some(&data_dir));
    voice.set_hold_to_talk(false).unwrap();
    let saved: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&scratch).unwrap()).unwrap();
    assert_eq!(saved["hold_to_talk"], false);
    assert!(
        std::fs::read_to_string(&scratch)
            .unwrap()
            .contains("isolated draft")
    );
    drop(data);
    crate::runtime_data::test_support::shutdown_test_host(&mut host);
    drop(host);
    std::fs::write(&scratch, b"{}trailing corruption").unwrap();
    let mut reopened = crate::runtime_data::test_support::start_test_host(data_dir).unwrap();
    let data = reopened.data();
    let (view, window) = super::add_rooted_seat(test_cx, |window, cx| {
        SeatView::new(data.clone(), target, None, window, cx).unwrap()
    });
    window
        .condition(&view, |view, _| matches!(view.current_run, Ok(None)))
        .await;
    window.update(|window, cx| {
        assert_eq!(
            view.read(cx).composer_error.as_deref(),
            Some(DRAFT_LOAD_ERROR)
        );
        view.update(cx, |view, cx| view.focus_composer(window, cx));
    });
    window.simulate_input("do not overwrite");
    window.update(|_, cx| {
        assert_eq!(
            view.read(cx).composer_error.as_deref(),
            Some(DRAFT_SAVE_ERROR)
        )
    });
    let first_error = window.update(|_, cx| view.read(cx).composer_error.clone().unwrap());
    window.simulate_input(" again");
    window.update(|_, cx| {
        let current_error = view.read(cx).composer_error.clone().unwrap();
        assert!(!std::sync::Arc::ptr_eq(&first_error, &current_error));
        let composer = view.read(cx).composer.clone();
        composer.update(cx, |_, cx| {
            cx.emit(crate::composer_pill::ComposerEvent::ErrorAction(
                crate::composer_pill::ComposerErrorAction::SaveDraft(first_error),
            ));
        });
        assert!(std::sync::Arc::ptr_eq(
            view.read(cx).composer_error.as_ref().unwrap(),
            &current_error,
        ));
    });
    assert_eq!(std::fs::read(&scratch).unwrap(), b"{}trailing corruption");
    drop(data);
    crate::runtime_data::test_support::shutdown_test_host(&mut reopened);
}

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "Covers typing, seat isolation, relaunch, and the failed history path together."
)]
async fn seat_composer_draft_survives_relaunch_when_transcript_history_fails(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let directory = TempDir::new().unwrap();
    let tokio_runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let runtime = tokio_runtime
        .block_on(Runtime::open_local(directory.path()))
        .unwrap();
    let project = hull_core::ProjectId::new();
    let seat_id = hull_core::SeatId::new();
    let target = SeatViewTarget {
        project: Some(project),
        seat: seat_id,
    };
    let data = crate::runtime_data::RuntimeProjectData::for_test_with_data_dir(
        runtime.clone(),
        tokio_runtime.handle().clone(),
        project,
        "Draft proof",
        directory.path().to_path_buf(),
    );
    let mut seat = seat_view_with_route(Ok(None));
    seat.project = project;
    seat.seat = seat_id;
    // Enable the latest-run history lookup for the seat.
    seat.current_run = Ok(None);
    let preferences_path = directory.path().join("preferences.json");
    assert!(!preferences_path.exists());
    // This local preview prefix persists through real typing without requesting seat control.
    let draft_text = "/context";

    let (first_view, first_window) = test_cx.add_window_view(|window, cx| {
        SeatView::new_with_draft_preferences_path(
            data.host_data(),
            target,
            Some((data.clone(), seat.clone())),
            preferences_path.clone(),
            window,
            cx,
        )
    });
    first_window.update(|window, cx| {
        first_view
            .read(cx)
            .editor
            .focus_handle(cx)
            .focus(window, cx);
    });
    first_window.simulate_input(draft_text);
    assert!(
        preferences_path.exists(),
        "typing the first draft creates preferences.json"
    );
    assert_eq!(
        crate::voice_preferences::load_seat_composer_draft(
            &preferences_path,
            Some(directory.path()),
            Some(project),
            seat_id,
        )
        .unwrap()
        .as_ref()
        .map(|draft| draft.text.as_str()),
        Some(draft_text),
        "typing in the seat composer writes the existing preferences file"
    );
    assert_eq!(
        crate::voice_preferences::load_seat_composer_draft(
            &preferences_path,
            Some(directory.path()),
            Some(project),
            hull_core::SeatId::new(),
        )
        .unwrap(),
        None,
        "drafts are isolated by seat"
    );

    assert_eq!(
        crate::voice_preferences::load_seat_composer_draft(
            &preferences_path,
            Some(directory.path()),
            Some(hull_core::ProjectId::new()),
            seat_id,
        )
        .unwrap(),
        None,
        "drafts are isolated by project"
    );
    drop(first_view);
    tokio_runtime
        .block_on(runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
    drop(tokio_runtime);
    // Dropping the test executor makes the reopened transcript page read fail predictably.
    let mut reopened_seat = seat.clone();
    reopened_seat.current_run = Ok(Some(RunId::new()));
    let (reopened_view, reopened_window) = test_cx.add_window_view(|window, cx| {
        SeatView::new_with_draft_preferences_path(
            data.host_data(),
            target,
            Some((data.clone(), reopened_seat.clone())),
            preferences_path.clone(),
            window,
            cx,
        )
    });
    reopened_window
        .condition(&reopened_view, |view, cx| {
            crate::transcript::tests::has_load_error(view.transcript.read(cx))
        })
        .await;
    reopened_window.update(|_, cx| {
        let view = reopened_view.read(cx);
        assert_eq!(view.editor.read(cx).value(), draft_text);
    });
}

#[gpui::test]
fn seat_composer_retries_draft_persistence_without_sending(test_cx: &mut gpui::TestAppContext) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let directory = TempDir::new().unwrap();
    let tokio_runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let runtime = tokio_runtime
        .block_on(Runtime::open_local(directory.path()))
        .unwrap();
    let project = hull_core::ProjectId::new();
    let seat_id = hull_core::SeatId::new();
    let target = SeatViewTarget {
        project: Some(project),
        seat: seat_id,
    };
    let data = crate::runtime_data::RuntimeProjectData::for_test_with_data_dir(
        runtime.clone(),
        tokio_runtime.handle().clone(),
        project,
        "Draft errors",
        directory.path().to_path_buf(),
    );
    let mut seat = seat_view_with_route(Ok(None));
    seat.project = project;
    seat.seat = seat_id;
    let preferences_path = directory.path().join("preferences.json");
    std::fs::create_dir(&preferences_path).unwrap();

    let (view, window) = super::add_rooted_seat(test_cx, |window, cx| {
        cx.new(|cx| {
            SeatView::new_with_draft_preferences_path(
                data.host_data(),
                target,
                Some((data.clone(), seat)),
                preferences_path.clone(),
                window,
                cx,
            )
        })
    });
    super::settle_toasts(window);
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert_eq!(
            view.read(cx).composer_error.as_deref(),
            Some(DRAFT_LOAD_ERROR),
        );
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|snapshot| snapshot.label() == Some(DRAFT_LOAD_ERROR))
        );
        view.read(cx).editor.focus_handle(cx).focus(window, cx);
    });
    window.simulate_input("keep this draft");
    window.simulate_input(" and keep the latest edit");
    super::settle_toasts(window);
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert_eq!(
            view.read(cx).composer_error.as_deref(),
            Some(DRAFT_SAVE_ERROR),
        );
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|snapshot| snapshot.label() == Some(DRAFT_SAVE_ERROR))
        );
        assert_eq!(
            view.read(cx).editor.read(cx).value(),
            "keep this draft and keep the latest edit"
        );
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(
                    |item| item.role() == Some(gpui::Role::Button) && item.label() == Some("Retry")
                ),
            "draft save failure offers Retry in its toast"
        );
    });
    std::fs::remove_dir(&preferences_path).unwrap();
    // The toast's Retry emits the composer's current error action; the click itself rides on toast
    // animation timing, so the test sends the event.
    window.update(|_, cx| {
        let error = view.read(cx).composer_error.clone().unwrap();
        let composer = view.read(cx).composer.clone();
        composer.update(cx, |_, cx| {
            cx.emit(crate::composer_pill::ComposerEvent::ErrorAction(
                crate::composer_pill::ComposerErrorAction::SaveDraft(error),
            ));
        });
    });
    window.run_until_parked();
    window.update(|_, cx| {
        let view = view.read(cx);
        assert!(view.composer_error.is_none());
        assert!(view.latest_submitted_run.is_none());
        assert!(!view.composer_sending);
        assert_eq!(
            view.editor.read(cx).value(),
            "keep this draft and keep the latest edit"
        );
    });
    assert!(
        std::fs::read_to_string(preferences_path)
            .unwrap()
            .contains("keep this draft and keep the latest edit")
    );

    tokio_runtime
        .block_on(runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
}

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "This verifies that scratch stores with shared IDs do not share composer drafts."
)]
fn seat_composer_drafts_do_not_cross_data_directories(test_cx: &mut gpui::TestAppContext) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let root = TempDir::new().unwrap();
    let first_data_dir = root.path().join("scratch-one");
    let second_data_dir = root.path().join("scratch-two");
    std::fs::create_dir_all(&first_data_dir).unwrap();
    std::fs::create_dir_all(&second_data_dir).unwrap();
    let tokio_runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let first_runtime = tokio_runtime
        .block_on(Runtime::open_local(&first_data_dir))
        .unwrap();
    let second_runtime = tokio_runtime
        .block_on(Runtime::open_local(&second_data_dir))
        .unwrap();
    let project = hull_core::ProjectId::new();
    let seat_id = hull_core::SeatId::new();
    let target = SeatViewTarget {
        project: Some(project),
        seat: seat_id,
    };
    let first_data = crate::runtime_data::RuntimeProjectData::for_test_with_data_dir(
        first_runtime.clone(),
        tokio_runtime.handle().clone(),
        project,
        "Scratch one",
        first_data_dir.clone(),
    );
    let second_data = crate::runtime_data::RuntimeProjectData::for_test_with_data_dir(
        second_runtime.clone(),
        tokio_runtime.handle().clone(),
        project,
        "Scratch two",
        second_data_dir.clone(),
    );
    let mut seat = seat_view_with_route(Ok(None));
    seat.project = project;
    seat.seat = seat_id;
    let preferences_path = root.path().join("shared-preferences/preferences.json");
    let draft_text = "only in scratch one";

    let (first_view, first_window) = test_cx.add_window_view(|window, cx| {
        SeatView::new_with_draft_preferences_path(
            first_data.host_data(),
            target,
            Some((first_data.clone(), seat.clone())),
            preferences_path.clone(),
            window,
            cx,
        )
    });
    first_window.simulate_input(draft_text);
    assert_eq!(
        crate::voice_preferences::load_seat_composer_draft(
            &preferences_path,
            Some(&first_data_dir),
            Some(project),
            seat_id,
        )
        .unwrap()
        .as_ref()
        .map(|draft| draft.text.as_str()),
        Some(draft_text)
    );
    assert_eq!(
        crate::voice_preferences::load_seat_composer_draft(
            &preferences_path,
            Some(&second_data_dir),
            Some(project),
            seat_id,
        )
        .unwrap(),
        None,
        "the same project and seat IDs in a separate data directory have no saved draft"
    );

    let (second_view, second_window) = test_cx.add_window_view(|window, cx| {
        SeatView::new_with_draft_preferences_path(
            second_data.host_data(),
            target,
            Some((second_data.clone(), seat.clone())),
            preferences_path.clone(),
            window,
            cx,
        )
    });
    second_window.update(|_, cx| {
        assert_eq!(second_view.read(cx).editor.read(cx).value(), "");
    });

    drop(first_view);
    drop(second_view);
    tokio_runtime
        .block_on(first_runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
    tokio_runtime
        .block_on(second_runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
}

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "Exercises attachment-only Schedule through remount, clear and host changes."
)]
async fn attachment_only_schedule_stays_selected_on_remount_but_not_new_host(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let directory = TempDir::new().unwrap();
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let runtime = executor
        .block_on(Runtime::open_local(directory.path()))
        .unwrap();
    let seat = seat_view_with_route(Ok(None));
    let target = SeatViewTarget {
        project: Some(seat.project),
        seat: seat.seat,
    };
    let data = crate::runtime_data::RuntimeProjectData::for_test_with_data_dir(
        runtime.clone(),
        executor.handle().clone(),
        seat.project,
        "project",
        directory.path().to_path_buf(),
    );
    let attachment = Arc::new(crate::runtime_data::PendingAttachment {
        display_name: "schedule.txt".to_owned(),
        contents: crate::runtime_data::AttachmentContent::File(
            b"scratch attachment payload".to_vec(),
        ),
    });
    data.host_data()
        .composer_attachments()
        .add(target.project, target.seat, [attachment], false);
    let path = directory.path().join("preferences.json");
    let (first, window) = test_cx.add_window_view(|window, cx| {
        SeatView::new_with_draft_preferences_path(
            data.host_data(),
            target,
            Some((data.clone(), seat.clone())),
            path.clone(),
            window,
            cx,
        )
    });
    window.update(|window, cx| {
        first.update(cx, |view, cx| view.set_project_lead(Some(true), cx));
        window.draw(cx).clear(cx);
    });
    let picker = window.update(|_, cx| first.read(cx).model_picker.clone().unwrap());
    window
        .condition(&picker, |picker, _| !picker.is_loading())
        .await;
    let schedule = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .iter()
            .find(|item| item.label() == Some("Schedule"))
            .unwrap()
            .bounds()
            .center()
    });
    window.simulate_click(schedule, gpui::Modifiers::default());
    assert!(window.update(|_, cx| first.read(cx).schedule_selected));
    window.update(|window, cx| first.update(cx, |view, cx| view.focus_composer(window, cx)));
    window.simulate_input("typed");
    window.simulate_keystrokes("secondary-a backspace");
    assert!(
        window.update(|_, cx| first.read(cx).schedule_selected),
        "the retained attachment keeps Schedule when text is cleared"
    );
    assert!(
        !std::fs::read_to_string(&path)
            .unwrap()
            .contains("scratch attachment payload")
    );
    let (reopened, window) = test_cx.add_window_view(|window, cx| {
        SeatView::new_with_draft_preferences_path(
            data.host_data(),
            target,
            Some((data.clone(), seat.clone())),
            path.clone(),
            window,
            cx,
        )
    });
    window.update(|_, cx| {
        let view = reopened.read(cx);
        assert!(
            view.schedule_selected,
            "the retained attachment keeps its schedule intent"
        );
        assert!(
            view.data
                .composer_attachments()
                .get(target.project, target.seat)
                .len()
                == 1
        );
        assert!(view.editor.read(cx).value().is_empty());
    });
    let fresh = crate::runtime_data::RuntimeProjectData::for_test_with_data_dir(
        runtime,
        executor.handle().clone(),
        seat.project,
        "project",
        directory.path().to_path_buf(),
    );
    let (restarted, window) = test_cx.add_window_view(|window, cx| {
        SeatView::new_with_draft_preferences_path(
            fresh.host_data(),
            target,
            Some((fresh.clone(), seat.clone())),
            path.clone(),
            window,
            cx,
        )
    });
    window.update(|_, cx| {
        let view = restarted.read(cx);
        assert!(
            !view.schedule_selected,
            "a new host has no retained attachment to schedule"
        );
        assert!(
            view.data
                .composer_attachments()
                .get(target.project, target.seat)
                .is_empty()
        );
        assert!(view.editor.read(cx).value().is_empty());
    });
    let (same_host, window) = test_cx.add_window_view(|window, cx| {
        SeatView::new_with_draft_preferences_path(
            data.host_data(),
            target,
            Some((data.clone(), seat.clone())),
            path.clone(),
            window,
            cx,
        )
    });
    window.update(|window, cx| window.draw(cx).clear(cx));
    let remove = window
        .debug_bounds("seat-chat.attachment-remove-0")
        .unwrap()
        .center();
    window.simulate_click(remove, gpui::Modifiers::default());
    assert!(
        !window.update(|_, cx| same_host.read(cx).schedule_selected),
        "removing the last draft item clears Schedule immediately"
    );
    window.update(|window, cx| same_host.update(cx, |view, cx| view.focus_composer(window, cx)));
    window.simulate_input("new unrelated message");
    assert!(!window.update(|_, cx| same_host.read(cx).schedule_selected));
    assert!(window.update(|_, cx| {
        same_host
            .read(cx)
            .data
            .composer_attachments()
            .get(target.project, target.seat)
            .is_empty()
    }));
    window.update(|window, cx| {
        same_host.update(cx, |view, cx| {
            view.set_project_lead(Some(true), cx);
            view.data.composer_attachments().add(
                target.project,
                target.seat,
                [Arc::new(crate::runtime_data::PendingAttachment {
                    display_name: "second.txt".to_owned(),
                    contents: crate::runtime_data::AttachmentContent::File(b"second".to_vec()),
                })],
                false,
            );
            cx.notify();
        });
        window.draw(cx).clear(cx);
    });
    let schedule_again = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .iter()
            .find(|item| item.label() == Some("Schedule"))
            .unwrap()
            .bounds()
            .center()
    });
    window.simulate_click(schedule_again, gpui::Modifiers::default());
    window.update(|window, cx| window.draw(cx).clear(cx));
    let remove_again = window
        .debug_bounds("seat-chat.attachment-remove-0")
        .unwrap()
        .center();
    window.simulate_click(remove_again, gpui::Modifiers::default());
    assert!(
        window.update(|_, cx| same_host.read(cx).schedule_selected),
        "removing an attachment keeps Schedule while text remains"
    );
    let (after_removal, window) = test_cx.add_window_view(|window, cx| {
        SeatView::new_with_draft_preferences_path(
            data.host_data(),
            target,
            Some((data.clone(), seat.clone())),
            path.clone(),
            window,
            cx,
        )
    });
    assert!(window.update(|_, cx| after_removal.read(cx).schedule_selected));
    window
        .update(|window, cx| after_removal.update(cx, |view, cx| view.focus_composer(window, cx)));
    window.simulate_keystrokes("secondary-a backspace");
    assert!(
        !window.update(|_, cx| after_removal.read(cx).schedule_selected),
        "clearing the last text with no attachment clears Schedule"
    );
}

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "Exercises scheduling draft persistence through the mounted composer and remount."
)]
async fn scheduled_draft_keeps_intent_across_remount_and_clears_with_text(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let directory = TempDir::new().unwrap();
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let runtime = executor
        .block_on(Runtime::open_local(directory.path()))
        .unwrap();
    let seat = seat_view_with_route(Ok(None));
    let target = SeatViewTarget {
        project: Some(seat.project),
        seat: seat.seat,
    };
    let data = crate::runtime_data::RuntimeProjectData::for_test_with_data_dir(
        runtime,
        executor.handle().clone(),
        seat.project,
        "project",
        directory.path().to_path_buf(),
    );
    let path = directory.path().join("preferences.json");
    let (first, window) = test_cx.add_window_view(|window, cx| {
        SeatView::new_with_draft_preferences_path(
            data.host_data(),
            target,
            Some((data.clone(), seat.clone())),
            path.clone(),
            window,
            cx,
        )
    });
    window.update(|window, cx| {
        first.update(cx, |view, cx| view.set_project_lead(Some(true), cx));
        window.draw(cx).clear(cx);
    });
    let picker = window.update(|_, cx| first.read(cx).model_picker.clone().unwrap());
    window
        .condition(&picker, |picker, _| !picker.is_loading())
        .await;
    let schedule = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .iter()
            .find(|item| item.label() == Some("Schedule"))
            .expect("schedule control")
            .bounds()
    });
    window.simulate_click(schedule.center(), gpui::Modifiers::default());
    window.update(|_, cx| assert!(first.read(cx).schedule_selected));
    window.simulate_click(schedule.center(), gpui::Modifiers::default());
    window.update(|_, cx| assert!(!first.read(cx).schedule_selected));
    window.simulate_click(schedule.center(), gpui::Modifiers::default());
    window.update(|_, cx| assert!(first.read(cx).schedule_selected));
    window.update(|window, cx| first.update(cx, |view, cx| view.focus_composer(window, cx)));
    window.simulate_input("Run this tomorrow");
    let saved = crate::voice_preferences::load_seat_composer_draft(
        &path,
        Some(directory.path()),
        target.project,
        target.seat,
    )
    .unwrap()
    .unwrap();
    assert_eq!(saved.text, "Run this tomorrow");
    assert!(saved.schedule);
    drop(first);
    let (reopened, window) = super::add_rooted_seat(test_cx, |window, cx| {
        cx.new(|cx| {
            SeatView::new_with_draft_preferences_path(
                data.host_data(),
                target,
                Some((data.clone(), seat.clone())),
                path.clone(),
                window,
                cx,
            )
        })
    });
    window.update(|window, cx| {
        reopened.update(cx, |view, cx| {
            assert_eq!(view.editor.read(cx).value().as_str(), "Run this tomorrow");
            assert!(view.schedule_selected);
            assert!(
                view.schedule_block_reason()
                    .unwrap()
                    .contains("Can't confirm")
            );
            view.send_message(cx);
            assert!(!view.composer_sending);
            assert_eq!(view.editor.read(cx).value().as_str(), "Run this tomorrow");
            view.set_project_lead(Some(false), cx);
            assert!(
                view.schedule_block_reason()
                    .unwrap()
                    .contains("project lead")
            );
        });
        window.draw(cx).clear(cx);
    });
    super::settle_toasts(window);
    let run_now = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        assert!(snapshots.iter().any(|item| item.label()
            == Some("This scheduled message needs a project lead. Choose Run now.")));
        assert!(
            !snapshots
                .iter()
                .any(|item| item.label() == Some("Schedule"))
        );
        snapshots
            .iter()
            .find(|item| item.label() == Some("Run now"))
            .expect("explicit conversion action")
            .bounds()
    });
    window.simulate_click(run_now.center(), gpui::Modifiers::default());
    window.update(|window, cx| {
        reopened.update(cx, |view, cx| {
            assert_eq!(view.schedule_block_reason(), None);
            assert_eq!(view.editor.read(cx).value().as_str(), "Run this tomorrow");
            view.focus_composer(window, cx);
        })
    });
    let saved = crate::voice_preferences::load_seat_composer_draft(
        &path,
        Some(directory.path()),
        target.project,
        target.seat,
    )
    .unwrap()
    .unwrap();
    assert!(!saved.schedule, "explicit conversion persists");
    window.simulate_keystrokes("secondary-a backspace");
    window.run_until_parked();
    assert_eq!(
        crate::voice_preferences::load_seat_composer_draft(
            &path,
            Some(directory.path()),
            target.project,
            target.seat
        )
        .unwrap(),
        None
    );
}

fn seat_view_with_route(route: Result<Option<String>, ViewError>) -> RuntimeSeatView {
    use hull_core::{ExecutionState, LastActivity, SeatAttention, UsageSubject, UsageTotals};
    let seat = hull_core::SeatId::new();
    RuntimeSeatView {
        project: hull_core::ProjectId::new(),
        seat,
        pod: None,
        display_name: "Seat".into(),
        icon: None,
        execution: ExecutionState::Idle,
        attention: SeatAttention::None,
        current_task: Ok(None),
        current_run: Ok(None),
        route_label: route,
        last_activity: LastActivity::Unknown,
        usage: UsageTotals::empty(UsageSubject::Seat(seat)),
    }
}

#[gpui::test]
async fn hull_draft_survives_remount_without_a_project(test_cx: &mut gpui::TestAppContext) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let directory = TempDir::new().unwrap();
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let runtime = executor
        .block_on(Runtime::open_local(directory.path()))
        .unwrap();
    let project = hull_core::ProjectId::new();
    let data = crate::runtime_data::RuntimeProjectData::for_test_with_data_dir(
        runtime,
        executor.handle().clone(),
        project,
        "test",
        directory.path().to_path_buf(),
    )
    .host_data();
    let target = SeatViewTarget {
        project: None,
        seat: data.hull_seat_id(),
    };
    let path = directory.path().join("preferences.json");
    let (view, window) = test_cx.add_window_view(|window, cx| {
        SeatView::new_with_draft_preferences_path(
            data.clone(),
            target,
            None,
            path.clone(),
            window,
            cx,
        )
    });
    window.simulate_input("draft for Hull");
    assert_eq!(
        crate::voice_preferences::load_seat_composer_draft(
            &path,
            Some(directory.path()),
            None,
            target.seat
        )
        .unwrap()
        .as_ref()
        .map(|draft| draft.text.as_str()),
        Some("draft for Hull")
    );
    drop(view);
    let (view, window) = test_cx.add_window_view(|window, cx| {
        SeatView::new_with_draft_preferences_path(
            data.clone(),
            target,
            None,
            path.clone(),
            window,
            cx,
        )
    });
    window.update(|_, cx| {
        assert_eq!(
            view.read(cx).editor.read(cx).value().as_str(),
            "draft for Hull"
        )
    });
    assert!(
        !SeatViewTarget {
            project: None,
            seat: hull_core::SeatId::new()
        }
        .is_valid(data.hull_seat_id())
    );
    assert!(
        !SeatViewTarget {
            project: Some(project),
            seat: data.hull_seat_id()
        }
        .is_valid(data.hull_seat_id())
    );
    let alternate = hull_core::SeatId::new();
    assert!(
        SeatViewTarget {
            project: None,
            seat: alternate
        }
        .is_valid(alternate)
    );
    assert!(
        !SeatViewTarget {
            project: None,
            seat: data.hull_seat_id()
        }
        .is_valid(alternate)
    );
}
