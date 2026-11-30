use super::*;
use std::os::unix::fs::PermissionsExt;

fn scratch_launch(root: &Path) -> crate::launch::AppLaunch {
    let shell = root.join("login-shell");
    std::fs::write(
        &shell,
        "#!/bin/sh\n[ \"$1\" = -l ] && [ \"$2\" = -c ] || exit 9\nexec /bin/sh -c \"$3\"\n",
    )
    .unwrap();
    std::fs::set_permissions(&shell, std::fs::Permissions::from_mode(0o700)).unwrap();
    crate::launch::AppLaunch {
        data_dir: Some(root.to_owned()),
        shell_path: Some(shell),
        inherited_shell_environment: vec![
            ("HOME".into(), root.as_os_str().to_owned()),
            ("PATH".into(), "/usr/bin:/bin".into()),
        ],
    }
}

#[gpui::test]
async fn clean_launch_opens_hull_chat_without_a_project(test_cx: &mut gpui::TestAppContext) {
    test_cx.executor().allow_parking();
    let root = tempfile::tempdir().unwrap();
    test_cx.update(|cx| {
        crate::theme::init_test_app(cx);
        cx.set_global(crate::keymap::KeymapState::load_from_path(
            root.path().join("keymap.json"),
        ));
    });
    let launch = scratch_launch(root.path());
    let (shell, window) = test_cx.add_window_view(|window, cx| AppShell::new(window, cx, launch));
    window
        .condition(&shell, |shell, _| {
            shell.hull_conversation.is_some() && shell.destination_restore_finished
        })
        .await;
    window.update(|_, cx| {
        let shell = shell.read(cx);
        assert_eq!(shell.destination, AppDestination::HullConversation);
        assert!(shell.runtime_data.is_none());
        assert!(shell.hull_conversation.is_some());
    });
    assert!(!root.path().join("project-id").exists());
}

#[gpui::test]
async fn saved_learned_screen_restores_settings_without_a_project(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    let root = tempfile::tempdir().unwrap();
    std::fs::write(
        root.path().join("last-destination.json"),
        r#"{"destination":"UserModel","project":null,"seat":null}"#,
    )
    .unwrap();
    test_cx.update(|cx| {
        crate::theme::init_test_app(cx);
        cx.set_global(crate::keymap::KeymapState::load_from_path(
            root.path().join("keymap.json"),
        ));
    });
    let launch = scratch_launch(root.path());
    let (shell, window) = test_cx.add_window_view(|window, cx| AppShell::new(window, cx, launch));
    window
        .condition(&shell, |shell, _| shell.destination_restore_finished)
        .await;
    window.update(|_, cx| {
        let shell = shell.read(cx);
        assert_eq!(shell.destination, AppDestination::Settings);
        assert!(shell.runtime_data.is_none());
        assert!(shell.settings_view.is_some());
    });
}

#[gpui::test]
async fn rapid_navigation_persists_the_last_screen(test_cx: &mut gpui::TestAppContext) {
    test_cx.executor().allow_parking();
    let root = tempfile::tempdir().unwrap();
    test_cx.update(|cx| {
        crate::theme::init_test_app(cx);
        cx.set_global(crate::keymap::KeymapState::load_from_path(
            root.path().join("keymap.json"),
        ));
    });
    let launch = scratch_launch(root.path());
    // Own this test context on the stack: add_window_view frees its returned context on quit.
    let handle = test_cx.add_window(|window, cx| AppShell::new(window, cx, launch));
    let shell = handle.root(test_cx).unwrap();
    let mut window = gpui::VisualTestContext::from_window(handle.into(), test_cx);
    window.run_until_parked();
    window
        .condition(&shell, |shell, _| shell.destination_restore_finished)
        .await;
    window.update(|window, cx| {
        shell.update(cx, |shell, cx| {
            shell.open_hull_conversation(window, cx);
            shell.open_settings(window, cx);
        })
    });
    window.cx.quit();
    let bytes = std::fs::read(root.path().join("last-destination.json")).unwrap();
    let saved: SavedDestination = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(saved.destination, AppDestination::Settings);
}

#[gpui::test]
async fn failed_screen_validation_reports_skipped_restore_until_navigation(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    let root = tempfile::tempdir().unwrap();
    let mut host =
        crate::runtime_data::test_support::start_test_host(root.path().to_owned()).unwrap();
    let project = crate::runtime_data::test_support::create_host_project(&host).project();
    crate::runtime_data::test_support::shutdown_test_host(&mut host);
    drop(host);
    std::fs::rename(
        root.path().join("test-project"),
        root.path().join("moved-project"),
    )
    .unwrap();
    let saved = SavedDestination {
        destination: AppDestination::ProjectHome,
        project: Some(project),
        seat: None,
    };
    std::fs::write(
        root.path().join("last-destination.json"),
        serde_json::to_vec(&saved).unwrap(),
    )
    .unwrap();
    test_cx.update(|cx| {
        crate::theme::init_test_app(cx);
        cx.set_global(crate::keymap::KeymapState::load_from_path(
            root.path().join("keymap.json"),
        ));
    });
    let launch = scratch_launch(root.path());
    let (shell, window) = test_cx.add_window_view(|window, cx| AppShell::new(window, cx, launch));
    window
        .condition(&shell, |shell, _| shell.destination_restore_finished)
        .await;
    window
        .executor()
        .advance_clock(std::time::Duration::from_secs(9));
    window.run_until_parked();
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        assert!(snapshots.iter().any(|item| {
            item.role() == Some(gpui::Role::Status)
                && item.label().is_some_and(|label| {
                    label.contains("The last project could not be loaded.")
                        && label.contains("Open the screen you want from the sidebar.")
                        && !label.contains("Try again")
                })
                && item.visible()
        }));
        shell.update(cx, |shell, cx| shell.open_settings(window, cx));
        window.draw(cx).clear(cx);
        assert!(shell.read(cx).destination_restore_error.is_none());
        assert_eq!(shell.read(cx).destination, AppDestination::Settings);
    });
}

#[gpui::test]
async fn unreadable_last_screen_stays_preserved_and_reports_saving_is_disabled(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    let root = tempfile::tempdir().unwrap();
    let saved_path = root.path().join("last-destination.json");
    std::fs::create_dir(&saved_path).unwrap();
    let sentinel = saved_path.join("keep");
    std::fs::write(&sentinel, "preserve this").unwrap();
    test_cx.update(|cx| {
        crate::theme::init_test_app(cx);
        cx.set_global(crate::keymap::KeymapState::load_from_path(
            root.path().join("keymap.json"),
        ));
    });
    let launch = scratch_launch(root.path());
    let (shell, window) = test_cx.add_window_view(|window, cx| AppShell::new(window, cx, launch));
    window
        .condition(&shell, |shell, _| shell.destination_read_error.is_some())
        .await;
    window.update(|window, cx| {
        shell.update(cx, |shell, cx| shell.open_settings(window, cx));
    });
    window
        .executor()
        .advance_clock(std::time::Duration::from_secs(9));
    window.run_until_parked();
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        assert!(snapshots.iter().any(|item| {
            item.role() == Some(gpui::Role::Status)
                && item.label().is_some_and(|label| {
                    label.contains("could not be read")
                        && label.contains("will not save the current screen")
                })
                && item.visible()
        }));
        assert!(
            !snapshots
                .iter()
                .any(|item| item.label() == Some("Retry saving last screen"))
        );
    });
    assert_eq!(std::fs::read_to_string(sentinel).unwrap(), "preserve this");
    assert!(saved_path.is_dir());
}

#[gpui::test]
async fn failed_last_screen_write_stays_recoverable_until_retry_succeeds(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    let root = tempfile::tempdir().unwrap();
    test_cx.update(|cx| {
        crate::theme::init_test_app(cx);
        cx.set_global(crate::keymap::KeymapState::load_from_path(
            root.path().join("keymap.json"),
        ));
    });
    let launch = scratch_launch(root.path());
    let (shell, window) = test_cx.add_window_view(|window, cx| AppShell::new(window, cx, launch));
    let saved_path = root.path().join("last-destination.json");
    window
        .condition(&shell, |shell, _| {
            shell.destination_restore_finished && saved_path.is_file()
        })
        .await;
    std::fs::remove_file(&saved_path).unwrap();
    std::fs::create_dir(&saved_path).unwrap();
    window.update(|window, cx| {
        shell.update(cx, |shell, cx| shell.open_settings(window, cx));
    });
    window
        .condition(&shell, |shell, _| shell.destination_write_failed)
        .await;
    window
        .executor()
        .advance_clock(std::time::Duration::from_secs(9));
    window.run_until_parked();
    let retry = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        assert!(snapshots.iter().any(|item| {
            item.role() == Some(gpui::Role::Status)
                && item.label() == Some(WRITE_ERROR)
                && item.visible()
        }));
        snapshots
            .iter()
            .find(|item| item.label() == Some("Retry saving last screen") && item.visible())
            .expect("last-screen Retry remains visible")
            .bounds()
    });
    std::fs::remove_dir(&saved_path).unwrap();
    window.simulate_click(retry.center(), gpui::Modifiers::default());
    window
        .condition(&shell, |shell, _| {
            !shell.destination_write_failed && saved_path.is_file()
        })
        .await;
    let saved: SavedDestination =
        serde_json::from_slice(&std::fs::read(saved_path).unwrap()).unwrap();
    assert_eq!(saved.destination, AppDestination::Settings);
}

#[gpui::test]
async fn stale_project_restores_hull_chat_and_preserves_no_project_state(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    let root = tempfile::tempdir().unwrap();
    let saved = SavedDestination {
        destination: AppDestination::ProjectHome,
        project: Some(ProjectId::new()),
        seat: None,
    };
    std::fs::write(
        root.path().join("last-destination.json"),
        serde_json::to_vec(&saved).unwrap(),
    )
    .unwrap();
    test_cx.update(|cx| {
        crate::theme::init_test_app(cx);
        cx.set_global(crate::keymap::KeymapState::load_from_path(
            root.path().join("keymap.json"),
        ));
    });
    let launch = scratch_launch(root.path());
    let (shell, window) = test_cx.add_window_view(|window, cx| AppShell::new(window, cx, launch));
    window
        .condition(&shell, |shell, _| shell.destination_restore_finished)
        .await;
    window.update(|_, cx| {
        let shell = shell.read(cx);
        assert_eq!(shell.destination, AppDestination::HullConversation);
        assert!(shell.runtime_data.is_none());
    });
    assert!(!root.path().join("project-id").exists());
}

#[gpui::test]
async fn navigation_before_host_startup_wins_over_saved_screen(test_cx: &mut gpui::TestAppContext) {
    test_cx.executor().allow_parking();
    let root = tempfile::tempdir().unwrap();
    let saved = SavedDestination {
        destination: AppDestination::HullConversation,
        project: None,
        seat: None,
    };
    std::fs::write(
        root.path().join("last-destination.json"),
        serde_json::to_vec(&saved).unwrap(),
    )
    .unwrap();
    test_cx.update(|cx| {
        crate::theme::init_test_app(cx);
        cx.set_global(crate::keymap::KeymapState::load_from_path(
            root.path().join("keymap.json"),
        ));
    });
    let launch = scratch_launch(root.path());
    let handle = test_cx.add_window(|window, cx| AppShell::new(window, cx, launch));
    let shell = handle.root(test_cx).unwrap();
    let mut window = gpui::VisualTestContext::from_window(handle.into(), test_cx);
    window.update(|window, cx| shell.update(cx, |shell, cx| shell.open_settings(window, cx)));
    window.run_until_parked();
    window
        .condition(&shell, |shell, _| shell.destination_restore_finished)
        .await;
    window.update(|_, cx| assert_eq!(shell.read(cx).destination, AppDestination::Settings));
}

#[gpui::test]
fn quitting_before_host_startup_reports_that_navigation_is_not_saved(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    let root = tempfile::tempdir().unwrap();
    let saved = SavedDestination {
        destination: AppDestination::HullConversation,
        project: None,
        seat: None,
    };
    std::fs::write(
        root.path().join("last-destination.json"),
        serde_json::to_vec(&saved).unwrap(),
    )
    .unwrap();
    test_cx.update(|cx| {
        crate::theme::init_test_app(cx);
        cx.set_global(crate::keymap::KeymapState::load_from_path(
            root.path().join("keymap.json"),
        ));
    });
    let launch = scratch_launch(root.path());
    let handle = test_cx.add_window(|window, cx| AppShell::new(window, cx, launch));
    let shell = handle.root(test_cx).unwrap();
    let mut window = gpui::VisualTestContext::from_window(handle.into(), test_cx);
    window.update(|window, cx| shell.update(cx, |shell, cx| shell.open_settings(window, cx)));
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item
                    .label()
                    .is_some_and(|label| label.contains(UNSAVED_DURING_STARTUP)))
        );
    });
    window.cx.quit();
    let bytes = std::fs::read(root.path().join("last-destination.json")).unwrap();
    let saved: SavedDestination = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(saved.destination, AppDestination::HullConversation);
}

#[gpui::test]
async fn second_app_cannot_overwrite_the_owning_apps_last_screen(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    let root = tempfile::tempdir().unwrap();
    let mut owner =
        crate::runtime_data::test_support::start_test_host(root.path().to_owned()).unwrap();
    let saved = SavedDestination {
        destination: AppDestination::HullConversation,
        project: None,
        seat: None,
    };
    let original = serde_json::to_vec(&saved).unwrap();
    std::fs::write(root.path().join("last-destination.json"), &original).unwrap();
    test_cx.update(|cx| {
        crate::theme::init_test_app(cx);
        cx.set_global(crate::keymap::KeymapState::load_from_path(
            root.path().join("keymap.json"),
        ));
    });
    let launch = scratch_launch(root.path());
    let handle = test_cx.add_window(|window, cx| AppShell::new(window, cx, launch));
    let shell = handle.root(test_cx).unwrap();
    let mut window = gpui::VisualTestContext::from_window(handle.into(), test_cx);
    window
        .condition(&shell, |shell, _| shell.runtime_startup_error.is_some())
        .await;
    window.update(|window, cx| shell.update(cx, |shell, cx| shell.open_settings(window, cx)));
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item
                    .label()
                    .is_some_and(|label| label.contains(UNSAVED_DURING_STARTUP)))
        );
    });
    window.cx.quit();
    assert_eq!(
        std::fs::read(root.path().join("last-destination.json")).unwrap(),
        original
    );
    crate::runtime_data::test_support::shutdown_test_host(&mut owner);
}

#[gpui::test]
async fn saved_settings_screen_is_restored(test_cx: &mut gpui::TestAppContext) {
    test_cx.executor().allow_parking();
    let root = tempfile::tempdir().unwrap();
    let saved = SavedDestination {
        destination: AppDestination::Settings,
        project: None,
        seat: None,
    };
    std::fs::write(
        root.path().join("last-destination.json"),
        serde_json::to_vec(&saved).unwrap(),
    )
    .unwrap();
    test_cx.update(|cx| {
        crate::theme::init_test_app(cx);
        cx.set_global(crate::keymap::KeymapState::load_from_path(
            root.path().join("keymap.json"),
        ));
    });
    let launch = scratch_launch(root.path());
    let (shell, window) = test_cx.add_window_view(|window, cx| AppShell::new(window, cx, launch));
    window
        .condition(&shell, |shell, _| shell.destination_restore_finished)
        .await;
    window.update(|_, cx| {
        let shell = shell.read(cx);
        assert_eq!(shell.destination, AppDestination::Settings);
        assert!(shell.settings_view.is_some());
    });
}

#[gpui::test]
async fn missing_seat_falls_back_to_hull_chat(test_cx: &mut gpui::TestAppContext) {
    test_cx.executor().allow_parking();
    let root = tempfile::tempdir().unwrap();
    let mut host =
        crate::runtime_data::test_support::start_test_host(root.path().to_owned()).unwrap();
    let project = crate::runtime_data::test_support::create_host_project(&host).project();
    crate::runtime_data::test_support::shutdown_test_host(&mut host);
    drop(host);
    let saved = SavedDestination {
        destination: AppDestination::Seats,
        project: Some(project),
        seat: Some(SeatId::new()),
    };
    std::fs::write(
        root.path().join("last-destination.json"),
        serde_json::to_vec(&saved).unwrap(),
    )
    .unwrap();
    test_cx.update(|cx| {
        crate::theme::init_test_app(cx);
        cx.set_global(crate::keymap::KeymapState::load_from_path(
            root.path().join("keymap.json"),
        ));
    });
    let launch = scratch_launch(root.path());
    let (shell, window) = test_cx.add_window_view(|window, cx| AppShell::new(window, cx, launch));
    window
        .condition(&shell, |shell, _| shell.destination_restore_finished)
        .await;
    window.update(|_, cx| {
        let shell = shell.read(cx);
        assert_eq!(shell.destination, AppDestination::HullConversation);
        assert_eq!(
            shell.runtime_data.as_ref().map(|data| data.project()),
            Some(project)
        );
    });
}

#[gpui::test]
async fn missing_mission_falls_back_to_hull_chat(test_cx: &mut gpui::TestAppContext) {
    test_cx.executor().allow_parking();
    let root = tempfile::tempdir().unwrap();
    let mut host =
        crate::runtime_data::test_support::start_test_host(root.path().to_owned()).unwrap();
    let project = crate::runtime_data::test_support::create_host_project(&host).project();
    crate::runtime_data::test_support::shutdown_test_host(&mut host);
    drop(host);
    let scope = hull_core::Scope::new(project, Some(hull_core::MissionId::new()), None).unwrap();
    let saved = SavedDestination {
        destination: AppDestination::ProjectScope(scope),
        project: Some(project),
        seat: None,
    };
    std::fs::write(
        root.path().join("last-destination.json"),
        serde_json::to_vec(&saved).unwrap(),
    )
    .unwrap();
    test_cx.update(|cx| {
        crate::theme::init_test_app(cx);
        cx.set_global(crate::keymap::KeymapState::load_from_path(
            root.path().join("keymap.json"),
        ));
    });
    let launch = scratch_launch(root.path());
    let (shell, window) = test_cx.add_window_view(|window, cx| AppShell::new(window, cx, launch));
    window
        .condition(&shell, |shell, _| shell.destination_restore_finished)
        .await;
    window.update(|_, cx| assert_eq!(shell.read(cx).destination, AppDestination::HullConversation));
}

#[gpui::test]
async fn malformed_destination_is_preserved_and_reported(test_cx: &mut gpui::TestAppContext) {
    test_cx.executor().allow_parking();
    let root = tempfile::tempdir().unwrap();
    std::fs::write(
        root.path().join("last-destination.json"),
        b"malformed-saved-screen",
    )
    .unwrap();
    test_cx.update(|cx| {
        crate::theme::init_test_app(cx);
        cx.set_global(crate::keymap::KeymapState::load_from_path(
            root.path().join("keymap.json"),
        ));
    });
    let launch = scratch_launch(root.path());
    let (shell, window) = super::super::startup_tests::mount_shell_with_toasts(test_cx, launch);
    window
        .condition(&shell, |shell, _| shell.destination_restore_finished)
        .await;
    let backups = std::fs::read_dir(root.path())
        .unwrap()
        .filter_map(Result::ok)
        .filter(|entry| {
            entry
                .file_name()
                .to_string_lossy()
                .starts_with("last-destination.invalid-")
        })
        .collect::<Vec<_>>();
    assert_eq!(backups.len(), 1);
    assert_eq!(
        std::fs::read(backups[0].path()).unwrap(),
        b"malformed-saved-screen"
    );
    let name = backups[0].file_name();
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| {
                    item.label().is_some_and(|label| {
                        label.starts_with("Previous screen file preserved.")
                            && label.ends_with(&*name.to_string_lossy())
                    })
                })
        );
    });
}

#[gpui::test]
async fn failed_screen_save_warns_until_the_same_screen_is_written(
    test_cx: &mut gpui::TestAppContext,
) {
    let clock = test_cx.executor();
    clock.allow_parking();
    let root = tempfile::tempdir().unwrap();
    test_cx.update(|cx| {
        crate::theme::init_test_app(cx);
        cx.set_global(crate::keymap::KeymapState::load_from_path(
            root.path().join("keymap.json"),
        ));
    });
    let launch = scratch_launch(root.path());
    let (shell, window) = super::super::startup_tests::mount_shell_with_toasts(test_cx, launch);
    window
        .condition(&shell, |shell, _| shell.destination_restore_finished)
        .await;
    window.run_until_parked();

    // A directory at the destination makes the atomic replace fail even as root.
    let path = root.path().join("last-destination.json");
    std::fs::remove_file(&path).unwrap();
    std::fs::create_dir(&path).unwrap();
    window.update(|window, cx| shell.update(cx, |shell, cx| shell.open_settings(window, cx)));
    window.run_until_parked();
    let has_warning = |window: &mut Window, cx: &mut gpui::App| {
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .iter()
            .any(|item| item.label() == Some(WRITE_ERROR))
    };
    assert!(window.update(has_warning));
    clock.advance_clock(std::time::Duration::from_secs(6));
    window.run_until_parked();
    assert!(window.update(has_warning));

    std::fs::remove_dir(&path).unwrap();
    window.update(|window, cx| shell.update(cx, |shell, cx| shell.open_settings(window, cx)));
    window.run_until_parked();
    let saved: SavedDestination = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    assert_eq!(saved.destination, AppDestination::Settings);
    clock.advance_clock(std::time::Duration::from_secs(1));
    window.run_until_parked();
    assert!(!window.update(has_warning));
}

#[gpui::test]
async fn palette_open_shortcuts_lands_on_the_shortcuts_page(test_cx: &mut gpui::TestAppContext) {
    test_cx.executor().allow_parking();
    let root = tempfile::tempdir().unwrap();
    test_cx.update(|cx| {
        crate::theme::init_test_app(cx);
        cx.set_global(crate::keymap::KeymapState::load_from_path(
            root.path().join("keymap.json"),
        ));
    });
    let launch = scratch_launch(root.path());
    let handle = test_cx.add_window(|window, cx| AppShell::new(window, cx, launch));
    let shell = handle.root(test_cx).unwrap();
    let mut window = gpui::VisualTestContext::from_window(handle.into(), test_cx);
    window.run_until_parked();
    window
        .condition(&shell, |shell, _| shell.destination_restore_finished)
        .await;
    window.update(|window, cx| shell.update(cx, |shell, cx| shell.open_palette(window, cx)));
    window.run_until_parked();
    let palette = window
        .read(|cx| shell.read(cx).palette.clone())
        .expect("palette is open");
    window.update(|_, cx| {
        palette.update(cx, |_, cx| {
            cx.emit(crate::palette::PaletteEvent::Execute {
                id: crate::palette::PaletteResultId::Command(
                    crate::palette::PaletteCommandId::OpenShortcuts,
                ),
                keyboard_navigation: false,
                query: String::new(),
            });
        });
    });
    window.run_until_parked();
    assert!(
        window.debug_bounds("settings-shortcuts-page").is_some(),
        "palette Open shortcuts must show the Shortcuts page"
    );
}

#[gpui::test]
async fn opening_settings_then_down_down_enter_reaches_the_shortcuts_page(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    let root = tempfile::tempdir().unwrap();
    test_cx.update(|cx| {
        crate::theme::init_test_app(cx);
        cx.set_global(crate::keymap::KeymapState::load_from_path(
            root.path().join("keymap.json"),
        ));
    });
    let launch = scratch_launch(root.path());
    let (shell, window) = test_cx.add_window_view(|window, cx| AppShell::new(window, cx, launch));
    window.simulate_resize(gpui::size(gpui::px(1280.), gpui::px(800.)));
    window.update(|window, cx| window.draw(cx).clear(cx));
    window
        .condition(&shell, |shell, _| shell.destination_restore_finished)
        .await;
    window.update(|window, cx| shell.update(cx, |shell, cx| shell.open_settings(window, cx)));
    window.update(|window, cx| window.draw(cx).clear(cx));
    window.simulate_keystrokes("down down enter");
    window.update(|window, cx| window.draw(cx).clear(cx));
    assert!(
        window.debug_bounds("settings-shortcuts-page").is_some(),
        "Settings opened from the keyboard: Down, Down, Enter must reach the Shortcuts page"
    );
}

#[gpui::test]
async fn palette_open_shortcuts_puts_keyboard_focus_on_its_page_entry(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    let root = tempfile::tempdir().unwrap();
    test_cx.update(|cx| {
        crate::theme::init_test_app(cx);
        cx.set_global(crate::keymap::KeymapState::load_from_path(
            root.path().join("keymap.json"),
        ));
    });
    let launch = scratch_launch(root.path());
    let (shell, window) = test_cx.add_window_view(|window, cx| AppShell::new(window, cx, launch));
    window.simulate_resize(gpui::size(gpui::px(1280.), gpui::px(800.)));
    window.update(|window, cx| window.draw(cx).clear(cx));
    window
        .condition(&shell, |shell, _| shell.destination_restore_finished)
        .await;
    window.update(|window, cx| shell.update(cx, |shell, cx| shell.open_palette(window, cx)));
    window.update(|window, cx| window.draw(cx).clear(cx));
    let palette = window
        .read(|cx| shell.read(cx).palette.clone())
        .expect("palette is open");
    window.update(|_, cx| {
        palette.update(cx, |_, cx| {
            cx.emit(crate::palette::PaletteEvent::Execute {
                id: crate::palette::PaletteResultId::Command(
                    crate::palette::PaletteCommandId::OpenShortcuts,
                ),
                keyboard_navigation: false,
                query: String::new(),
            });
        });
    });
    window.update(|window, cx| window.draw(cx).clear(cx));
    // Enter on the entry that is shown must keep Shortcuts shown; focus left on Providers would jump away.
    window.simulate_keystrokes("enter");
    window.update(|window, cx| window.draw(cx).clear(cx));
    assert!(
        window.debug_bounds("settings-shortcuts-page").is_some(),
        "Enter on the displayed Shortcuts entry must keep the Shortcuts page"
    );
}
