use super::super::initial_destination;
use super::*;
use crate::launch::AppLaunch;
use gpui::AppContext as _;

#[test]
fn clean_launch_opens_hull_chat() {
    let launch = AppLaunch {
        data_dir: None,
        fixture: None,
    };
    assert!(matches!(
        initial_destination(&launch),
        AppDestination::HullConversation
    ));
}

#[test]
fn capture_launch_preserves_fixture_destination() {
    let launch = AppLaunch {
        data_dir: None,
        fixture: Some(crate::fixtures::fixture_snapshot(
            crate::fixtures::AppScreen::Populated,
        )),
    };
    assert!(matches!(
        initial_destination(&launch),
        AppDestination::Seats
    ));
}

#[test]
fn destination_preferences_preserve_existing_settings() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("preferences.json");
    std::fs::write(&path, r#"{"hold_to_talk":false}"#).unwrap();
    let saved = SavedDestination {
        destination: AppDestination::Seats,
        project: Some(ProjectId::new()),
        seat: Some(SeatId::new()),
    };
    save_destination(&path, &saved).unwrap();
    assert_eq!(load_destination(&path).unwrap(), Some(saved));
    assert_eq!(
        crate::voice_preferences::read_preferences(&path).unwrap()["hold_to_talk"],
        false
    );
}

#[test]
fn project_free_screens_restore_without_selecting_a_project() {
    let directory = tempfile::tempdir().unwrap();
    let host = crate::runtime_data::RuntimeHost::start_at(directory.path().to_path_buf()).unwrap();
    let executor = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    for destination in [
        AppDestination::HullConversation,
        AppDestination::Inbox,
        AppDestination::Settings,
        AppDestination::AwayBriefing,
    ] {
        let saved = SavedDestination {
            destination,
            project: None,
            seat: None,
        };
        let (project, seat) = executor
            .block_on(resolve_destination(&host.data(), &saved))
            .unwrap()
            .unwrap();
        assert!(project.is_none());
        assert!(seat.is_none());
    }
}

#[test]
fn missing_selected_project_does_not_prevent_global_screen_restoration() {
    let directory = tempfile::tempdir().unwrap();
    let host = crate::runtime_data::RuntimeHost::start_at(directory.path().to_path_buf()).unwrap();
    let executor = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    for destination in [
        AppDestination::HullConversation,
        AppDestination::Inbox,
        AppDestination::Settings,
    ] {
        let saved = SavedDestination {
            destination,
            project: Some(ProjectId::new()),
            seat: None,
        };
        let (project, seat) = executor
            .block_on(resolve_destination(&host.data(), &saved))
            .unwrap()
            .unwrap();
        assert!(project.is_none());
        assert!(seat.is_none());
    }
    let saved = SavedDestination {
        destination: AppDestination::ProjectHome,
        project: Some(ProjectId::new()),
        seat: None,
    };
    assert!(
        executor
            .block_on(resolve_destination(&host.data(), &saved))
            .unwrap()
            .is_none()
    );
}

#[test]
fn transient_project_list_failure_does_not_replace_saved_destination() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("preferences.json");
    let saved = SavedDestination {
        destination: AppDestination::Settings,
        project: None,
        seat: None,
    };
    save_destination(&path, &saved).unwrap();
    let host = crate::runtime_data::RuntimeHost::start_at(directory.path().to_path_buf()).unwrap();
    let stopped = host.data();
    drop(host);
    let executor = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    executor.block_on(async {
        while stopped.wait_for_read_capacity().await {
            tokio::task::yield_now().await;
        }
    });
    assert!(
        executor
            .block_on(resolve_destination(&stopped, &saved))
            .is_err()
    );
    assert_eq!(load_destination(&path).unwrap(), Some(saved.clone()));
    let other = tempfile::tempdir().unwrap();
    let recovered = crate::runtime_data::RuntimeHost::start_at(other.path().to_path_buf()).unwrap();
    assert!(
        executor
            .block_on(resolve_destination(&recovered.data(), &saved))
            .unwrap()
            .is_some()
    );
    assert_eq!(load_destination(&path).unwrap(), Some(saved));
}

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "Exercises admission, persistence, and deferred selection through one mounted shell"
)]
fn starting_work_persists_the_admitted_owner_before_project_load(
    test_cx: &mut gpui::TestAppContext,
) {
    use hull_runtime::{
        ConfiguredRouteSummary, HostProviderRouteSettings, ProviderId, ProviderRegistration, Route,
        RouteId, Runtime, RuntimeCommand, Store,
        testing::{ScriptedProvider, text_turn},
    };
    use std::sync::Arc;

    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    test_cx.update(|cx| cx.set_global(crate::keymap::KeymapState::default()));
    let directory = tempfile::tempdir().unwrap();
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let route = RouteId::from("scripted-route");
    let provider_id = ProviderId::from("scripted");
    let runtime = Runtime::new(
        Store::open(directory.path().join("hull.sqlite")).unwrap(),
        directory.path().join("artifacts"),
        vec![Route::new(
            route.clone(),
            provider_id.clone(),
            "https://example.invalid",
            "model",
            None,
        )],
        vec![ProviderRegistration {
            id: provider_id,
            name: "Scripted".into(),
            adapter: Arc::new(ScriptedProvider::new(vec![text_turn("Done")])),
        }],
    )
    .unwrap();
    let settings = HostProviderRouteSettings {
        default_route: Some(route.clone()),
        route_source: Some(hull_core::SourceRevision::new(
            hull_core::ProjectRelativePath::new("routes/test.toml").unwrap(),
            hull_core::ContentHash::sha256(b"test route"),
        )),
        request_defaults: vec![],
        configured_routes: vec![route.clone()],
        route_summaries: vec![ConfiguredRouteSummary {
            id: route,
            provider_id: "scripted".into(),
            model: "model".into(),
            provider_name: "OpenAI",
            oauth_provider: None,
            authentication_configured: true,
        }],
    };
    runtime
        .set_initial_host_provider_route_settings(settings.clone())
        .unwrap();
    let project = ProjectId::new();
    executor
        .block_on(runtime.submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "Project".into(),
            root: directory.path().to_path_buf(),
        }))
        .unwrap();
    let host = crate::runtime_data::RuntimeHostData::for_test(
        runtime.clone(),
        executor.handle().clone(),
        project,
        settings,
    );
    let (mut admissions, _) = host.subscribe_run_streams();
    let data = host.for_project(project, "Project");
    let (shell, window) = test_cx.add_window_view(|window, cx| {
        super::super::AppShell::new(
            window,
            cx,
            AppLaunch {
                data_dir: None,
                fixture: Some(crate::fixtures::fixture_snapshot(
                    crate::fixtures::AppScreen::NoSeats,
                )),
            },
        )
    });
    window.update(|_, cx| {
        shell.update(cx, |shell, cx| {
            shell.capture_mode = false;
            shell.runtime_data_dir = Some(directory.path().to_path_buf());
            shell.runtime_data = Some(data);
            cx.notify();
        });
    });
    window.simulate_keystrokes("cmd-n");
    window.simulate_input("Write a short note");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        window.run_until_parked();
        let ready = window.update(|_, cx| {
            shell
                .read(cx)
                .new_work
                .as_ref()
                .is_some_and(|composer| composer.read(cx).palette_start_reason().is_none())
        });
        if ready {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "composer did not become ready"
        );
        std::thread::yield_now();
    }
    let owner = SeatId::new();
    executor
        .block_on(runtime.submit(RuntimeCommand::CreateSeat {
            command_id: CommandId::new(),
            project,
            seat: owner,
            name: "Existing owner".into(),
            role: "worker".into(),
        }))
        .unwrap();
    window.simulate_keystrokes("cmd-enter");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        window.run_until_parked();
        if window.update(|_, cx| shell.read(cx).started_seat_to_select.is_some()) {
            break;
        }
        assert!(std::time::Instant::now() < deadline, "work did not start");
        std::thread::yield_now();
    }
    let admitted = admissions.try_recv().expect("the Runtime admitted the run");
    assert_eq!(admitted.project, Some(project));
    assert_eq!(admitted.owner, owner);
    let saved = load_destination(&directory.path().join("preferences.json"))
        .unwrap()
        .unwrap();
    assert_eq!(saved.destination, AppDestination::Seats);
    assert_eq!(saved.project, Some(project));
    assert_eq!(saved.seat, Some(admitted.owner));
    window.update(|_, cx| {
        shell.update(cx, |shell, cx| {
            assert_eq!(
                shell.started_seat_to_select.as_deref(),
                Some(admitted.owner.to_string().as_str())
            );
            assert!(shell.selected_index.is_none());
            shell.request_project_entry_load(cx);
        });
    });
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        window.run_until_parked();
        let selected = window.update(|_, cx| {
            let shell = shell.read(cx);
            shell
                .selected_index
                .and_then(|index| shell.snapshot.seats.get(index))
                .is_some_and(|seat| seat.id == admitted.owner.to_string())
        });
        if selected {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "run owner was not selected after load"
        );
        std::thread::yield_now();
    }
    assert_eq!(
        load_destination(&directory.path().join("preferences.json")).unwrap(),
        Some(saved)
    );
}

#[gpui::test]
fn restored_settings_returns_to_hull_without_a_saved_return_context(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.update(crate::theme::init_test_app);
    test_cx.update(|cx| cx.set_global(crate::keymap::KeymapState::default()));
    let (shell, window) = test_cx.add_window_view(|window, cx| {
        super::super::AppShell::new(
            window,
            cx,
            AppLaunch {
                data_dir: None,
                fixture: Some(crate::fixtures::fixture_snapshot(
                    crate::fixtures::AppScreen::NoSeats,
                )),
            },
        )
    });
    window.update(|window, cx| {
        shell.update(cx, |shell, cx| {
            shell.destination = AppDestination::Settings;
            shell.open_settings(window, cx);
            assert!(shell.return_from_settings(window, cx));
            assert_eq!(shell.destination, AppDestination::HullConversation);
        })
    });
}

#[gpui::test]
fn startup_retry_restores_saved_destination(test_cx: &mut gpui::TestAppContext) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    test_cx.update(|cx| cx.set_global(crate::keymap::KeymapState::default()));
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("preferences.json");
    let saved = SavedDestination {
        destination: AppDestination::Settings,
        project: None,
        seat: None,
    };
    save_destination(&path, &saved).unwrap();
    let blocker = hull_runtime::Store::open(directory.path().join("hull.sqlite")).unwrap();
    let (shell, window) = test_cx.add_window_view(|window, cx| {
        super::super::AppShell::new(
            window,
            cx,
            AppLaunch {
                data_dir: Some(directory.path().to_path_buf()),
                fixture: None,
            },
        )
    });
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        window.run_until_parked();
        if window.update(|_, cx| shell.read(cx).runtime_startup_error.is_some()) {
            break;
        }
        assert!(std::time::Instant::now() < deadline, "startup did not fail");
        std::thread::yield_now();
    }
    assert_eq!(load_destination(&path).unwrap(), Some(saved.clone()));
    drop(blocker);
    window.update(|window, cx| window.draw(cx).clear(cx));
    let retry = window.debug_bounds("runtime-bootstrap-retry").unwrap();
    window.simulate_click(retry.center(), gpui::Modifiers::default());
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        window.run_until_parked();
        if window.update(|_, cx| shell.read(cx).destination == AppDestination::Settings) {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "retry did not restore Settings"
        );
        std::thread::yield_now();
    }
    assert_eq!(load_destination(&path).unwrap(), Some(saved));
}

#[gpui::test]
fn startup_failure_preserves_saved_destination_and_user_navigation(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.update(crate::theme::init_test_app);
    test_cx.update(|cx| cx.set_global(crate::keymap::KeymapState::default()));
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("preferences.json");
    let saved = SavedDestination {
        destination: AppDestination::Settings,
        project: None,
        seat: None,
    };
    save_destination(&path, &saved).unwrap();
    let (shell, window) = test_cx.add_window_view(|window, cx| {
        super::super::AppShell::new(
            window,
            cx,
            AppLaunch {
                data_dir: None,
                fixture: Some(crate::fixtures::fixture_snapshot(
                    crate::fixtures::AppScreen::NoSeats,
                )),
            },
        )
    });
    window.update(|_, cx| {
        shell.update(cx, |shell, cx| {
            shell.capture_mode = false;
            shell.runtime_data_dir = Some(directory.path().to_path_buf());
            shell.destination = AppDestination::HullConversation;
            let preserved = directory.path().join("preserved-preferences.json");
            std::fs::rename(&path, &preserved).unwrap();
            std::fs::create_dir(&path).unwrap();
            assert!(shell.restore_destination(cx));
            assert!(shell.runtime_startup_error.is_some());
            std::fs::remove_dir(&path).unwrap();
            std::fs::rename(preserved, &path).unwrap();
            assert_eq!(shell.destination, AppDestination::HullConversation);
            assert_eq!(shell.destination_generation, 0);
            assert_eq!(load_destination(&path).unwrap(), Some(saved));
            shell.set_destination(AppDestination::Inbox, cx);
            let user_choice = load_destination(&path).unwrap();
            shell.runtime_host_failed("retry failed".to_owned(), cx);
            assert_eq!(shell.destination, AppDestination::Inbox);
            assert_ne!(shell.destination_generation, 0);
            assert_eq!(load_destination(&path).unwrap(), user_choice);
        })
    });
}

#[test]
fn restored_seat_requires_its_project_and_seat_to_exist() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("preferences.json");
    let host = crate::runtime_data::RuntimeHost::start_at(directory.path().to_path_buf()).unwrap();
    let project = crate::runtime_data::test_support::create_host_project(&host);
    let executor = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let selection = super::super::ProjectSelection::new(project.project(), CommandId::new());
    let snapshot = executor
        .block_on(project.load_project(selection))
        .result
        .unwrap();
    let seat = snapshot.seats.first().unwrap().seat;
    let mut saved = SavedDestination {
        destination: AppDestination::Seats,
        project: Some(project.project()),
        seat: Some(seat),
    };
    save_destination(&path, &saved).unwrap();
    let restored = load_destination(&path).unwrap().unwrap();
    let (restored_project, restored_seats) = executor
        .block_on(resolve_destination(&host.data(), &restored))
        .unwrap()
        .unwrap();
    assert_eq!(restored_project.unwrap().project(), project.project());
    assert!(
        restored_seats
            .unwrap()
            .seats
            .iter()
            .any(|item| item.seat == seat)
    );
    saved.seat = Some(SeatId::new());
    assert!(
        executor
            .block_on(resolve_destination(&host.data(), &saved))
            .unwrap()
            .is_none()
    );
    saved.project = Some(ProjectId::new());
    assert!(
        executor
            .block_on(resolve_destination(&host.data(), &saved))
            .unwrap()
            .is_none()
    );
    saved.project = Some(project.project());
    saved.seat = Some(seat);
    std::fs::remove_dir_all(directory.path().join("test-project")).unwrap();
    assert!(
        executor
            .block_on(resolve_destination(&host.data(), &saved))
            .unwrap()
            .is_some()
    );
}

#[gpui::test]
fn restored_global_inbox_opens_without_the_previous_project(test_cx: &mut gpui::TestAppContext) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    test_cx.update(|cx| cx.set_global(crate::keymap::KeymapState::default()));
    let directory = tempfile::tempdir().unwrap();
    save_destination(
        &directory.path().join("preferences.json"),
        &SavedDestination {
            destination: AppDestination::Inbox,
            project: Some(ProjectId::new()),
            seat: None,
        },
    )
    .unwrap();
    let (shell, window) = test_cx.add_window_view(|window, cx| {
        super::super::AppShell::new(
            window,
            cx,
            AppLaunch {
                data_dir: Some(directory.path().to_path_buf()),
                fixture: None,
            },
        )
    });
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        window.run_until_parked();
        window.update(|window, cx| window.draw(cx).clear(cx));
        if window.update(|_, cx| shell.read(cx).inbox.is_some()) {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "global Inbox did not open"
        );
        std::thread::yield_now();
    }
    window.update(|_, cx| {
        let shell = shell.read(cx);
        assert_eq!(shell.destination, AppDestination::Inbox);
        assert!(shell.runtime_data.is_none());
        assert!(shell.runtime_startup_error.is_none());
    });
}
