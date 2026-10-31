use super::*;
use crate::hull_conversation::HullConversationView;
use crate::shell::runtime_data::{HullConversationController, RuntimeProjectData};
use crate::shell::{AppDestination, AppShell};
use hull_core::{CommandId, ProjectId};
use hull_runtime::{Runtime, Store};

fn pump_host_until(
    executor: &tokio::runtime::Runtime,
    window: &mut gpui::VisualTestContext,
    harness: &gpui::Entity<PaletteActivationHarness>,
    ready: impl Fn(&AppShell) -> bool,
) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        executor.block_on(async {
            tokio::time::sleep(std::time::Duration::from_millis(1)).await;
        });
        window.run_until_parked();
        if window.update(|_, cx| ready(harness.read(cx).shell.read(cx))) {
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "host entry did not settle"
        );
    }
}

#[gpui::test]
fn explicit_entry_ignores_stale_failure_and_keeps_failed_projects_readable(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.update(gpui_kit::init);
    let root = tempfile::tempdir().unwrap();
    let executor = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let host = crate::shell::runtime_data::RuntimeHost::with_test_executor(
        root.path().to_path_buf(),
        executor.handle().clone(),
    )
    .unwrap();
    let broken = ProjectId::new();
    let valid = ProjectId::new();
    let folder = root.path().join("valid");
    std::fs::create_dir(&folder).unwrap();
    for (project, name, folder) in [(broken, "Rootless", None), (valid, "Valid", Some(folder))] {
        executor
            .block_on(host.data().submit_project_command(
                hull_runtime::RuntimeCommand::CreateProject {
                    command_id: CommandId::new(),
                    project,
                    name: name.into(),
                    root: folder,
                },
            ))
            .unwrap();
    }
    let (harness, window) = test_cx.add_window_view(|window, cx| {
        let shell = new_shortcuts_shell(window, cx);
        shell.update(cx, |shell, cx| {
            shell.runtime_data = None;
            shell.runtime_host = Some(host.clone());
            shell.capture_mode = false;
            shell.switch_project(broken, "Rootless".into(), cx);
            shell.switch_project(valid, "Valid".into(), cx);
        });
        PaletteActivationHarness { shell }
    });
    pump_host_until(&executor, window, &harness, |shell| {
        !shell.load_in_flight
            && !shell.load_pending
            && shell.project_home_task.is_none()
            && shell.snapshot.seats.len() == 1
    });
    let lead = window.update(|_, cx| {
        let shell = harness.read(cx).shell.clone();
        shell.update(cx, |shell, cx| {
            let home = shell.project_home.as_ref().unwrap();
            assert_eq!(home.project, valid);
            assert_eq!(
                home.recovery_issue, None,
                "old rootless failure cannot replace Valid"
            );
            let lead = shell.snapshot.seats[0].id.clone();
            shell.switch_project(valid, "Valid".into(), cx);
            lead
        })
    });
    pump_host_until(&executor, window, &harness, |shell| {
        !shell.load_in_flight && shell.project_home_task.is_none()
    });
    window.update(|_, cx| {
        harness.read(cx).shell.clone().update(cx, |shell, cx| {
            assert_eq!(shell.snapshot.seats.len(), 1);
            assert_eq!(
                shell.snapshot.seats[0].id, lead,
                "same-project entry is idempotent"
            );
            shell.switch_project(broken, "Rootless".into(), cx);
        });
    });
    pump_host_until(&executor, window, &harness, |shell| {
        !shell.load_in_flight && shell.project_home_task.is_none()
    });
    window.update(|_, cx| {
        let shell = harness.read(cx).shell.clone();
        shell.update(cx, |shell, cx| {
            let home = shell.project_home.as_ref().unwrap();
            assert_eq!(home.project, broken);
            assert_eq!(
                home.recovery_issue,
                Some(crate::shell::runtime_data::ProjectRecoveryIssue::MissingRoot)
            );
            assert!(matches!(
                home.metadata,
                crate::project_home::ProjectHomeSection::Ready(_)
            ));
            assert!(
                shell.snapshot.seats.is_empty(),
                "failed activation cannot provision a lead"
            );

            let failed_selection = home.selection;
            shell.switch_project(broken, "Rootless".into(), cx);
            assert_ne!(
                shell.project_home.as_ref().unwrap().selection,
                failed_selection,
                "reselecting the failed project schedules a fresh home read"
            );
            assert!(
                shell.load_in_flight || shell.load_pending,
                "reselecting the failed project retries activation and recovery"
            );
        });
    });
    pump_host_until(&executor, window, &harness, |shell| {
        !shell.load_in_flight && !shell.load_pending && shell.project_home_task.is_none()
    });
    window.update(|_, cx| {
        let shell = harness.read(cx).shell.read(cx);
        let home = shell.project_home.as_ref().unwrap();
        assert_eq!(home.project, broken);
        assert_eq!(
            home.recovery_issue,
            Some(crate::shell::runtime_data::ProjectRecoveryIssue::MissingRoot)
        );
        assert!(matches!(
            home.metadata,
            crate::project_home::ProjectHomeSection::Ready(_)
        ));
        assert!(shell.snapshot.seats.is_empty());
    });
}

#[gpui::test]
fn project_free_host_keeps_hull_available_when_a_project_is_created(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.update(gpui_kit::init);
    let root = tempfile::tempdir().expect("isolated host directory");
    let executor = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("test caller executor");
    let host = crate::shell::runtime_data::RuntimeHost::with_test_executor(
        root.path().to_path_buf(),
        executor.handle().clone(),
    )
    .expect("project-free host starts");
    assert!(host.selected_project_data().is_none());
    assert_eq!(
        executor
            .block_on(host.data().load_projects(0, 10))
            .result
            .unwrap()
            .projects,
        [] as [hull_runtime::ProjectListItem; 0]
    );
    let (harness, window) = test_cx.add_window_view(|window, cx| {
        let shell = new_shortcuts_shell(window, cx);
        shell.update(cx, |shell, cx| {
            shell.runtime_data = None;
            shell.runtime_host = Some(host.clone());
            shell.capture_mode = false;
            shell.open_hull_conversation(window, cx);
        });
        PaletteActivationHarness { shell }
    });
    let view_id = window.update(|_, cx| {
        let shell = harness.read(cx).shell.read(cx);
        assert!(shell.destination == AppDestination::HullConversation);
        assert!(shell.runtime_data.is_none());
        shell.hull_conversation.as_ref().unwrap().entity_id()
    });

    let project = ProjectId::new();
    let project_root = root.path().join("explicit-project");
    std::fs::create_dir(&project_root).unwrap();
    window.update(|_, cx| {
        harness.read(cx).shell.clone().update(cx, |shell, cx| {
            shell.submit_project_command(
                hull_runtime::RuntimeCommand::CreateProject {
                    command_id: CommandId::new(),
                    project,
                    name: "Explicit project".into(),
                    root: Some(project_root),
                },
                Some((project, "Explicit project".into())),
                cx,
            );
        });
    });
    pump_host_until(&executor, window, &harness, |shell| {
        shell.project_command_task.is_none()
            && !shell.load_in_flight
            && shell.project_home_task.is_none()
            && shell.snapshot.seats.len() == 1
    });
    window.update(|window, cx| {
        let shell = harness.read(cx).shell.clone();
        shell.update(cx, |shell, cx| {
            assert_eq!(
                shell.snapshot.seats.len(),
                1,
                "explicit entry provisions a lead"
            );
            assert!(shell.destination == AppDestination::ProjectHome);
            assert_eq!(shell.runtime_data.as_ref().unwrap().project(), project);
            assert!(std::sync::Arc::ptr_eq(
                shell.runtime_host.as_ref().unwrap(),
                &host
            ));
            shell.open_settings(window, cx);
            shell.open_hull_conversation(window, cx);
            assert!(shell.destination == AppDestination::HullConversation);
            assert_eq!(shell.runtime_data.as_ref().unwrap().project(), project);
            assert_eq!(
                shell.hull_conversation.as_ref().unwrap().entity_id(),
                view_id
            );
        });
    });
}

#[gpui::test]
fn hull_navigation_retains_view_project_and_composer_focus(test_cx: &mut gpui::TestAppContext) {
    test_cx.update(gpui_kit::init);
    let root = tempfile::tempdir().expect("isolated data directory");
    // GPUI's deterministic scheduler requires completion wakes on this test thread.
    let executor = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("Runtime executor starts");
    let project = ProjectId::new();
    let store = Store::open(root.path().join("hull.sqlite")).expect("test Store opens");
    store
        .create_project(CommandId::new(), project, "Selected project")
        .expect("project persists");
    let runtime =
        Runtime::new(store, root.path().join("artifacts"), vec![], vec![]).expect("Runtime starts");
    let data = RuntimeProjectData::for_test(
        runtime.clone(),
        executor.handle().clone(),
        project,
        "Selected project",
    );
    let controller = HullConversationController::new(runtime, executor.handle().clone());
    let (harness, window) = test_cx.add_window_view(|window, cx| {
        let shell = cx.new(|cx| {
            AppShell::new(
                window,
                cx,
                crate::launch::AppLaunch {
                    data_dir: None,
                    fixture: Some(fixture_snapshot(AppScreen::Populated)),
                    capture_decision: None,
                    capture_answered: false,
                    capture_retry_proposal: false,
                    provider_usage_fixture: None,
                },
            )
        });
        shell.update(cx, |shell, cx| {
            shell.runtime_data = Some(data);
            shell.hull_conversation =
                Some(cx.new(|cx| HullConversationView::new(controller, window, cx)));
        });
        PaletteActivationHarness { shell }
    });

    executor.block_on(async { tokio::task::yield_now().await });
    window.run_until_parked();

    window.update(|window, cx| {
        let shell = harness.read(cx).shell.clone();
        shell.update(cx, |shell, cx| {
            shell.open_hull_conversation(window, cx);
            let view = shell.hull_conversation.clone().expect("retained Hull view");
            let identity = view.entity_id();
            assert!(shell.destination == AppDestination::HullConversation);
            assert_eq!(
                shell.runtime_data.as_ref().map(RuntimeProjectData::project),
                Some(project)
            );

            shell.open_settings(window, cx);
            shell.open_hull_conversation(window, cx);
            assert_eq!(
                shell
                    .hull_conversation
                    .as_ref()
                    .map(gpui::Entity::entity_id),
                Some(identity)
            );
            assert_eq!(
                shell.runtime_data.as_ref().map(RuntimeProjectData::project),
                Some(project)
            );

            view.update(cx, |view, cx| view.focus_composer(window, cx));
            let composer_focus = window.focused(cx).expect("composer receives focus");
            shell.remember_palette_focus(window, cx);
            shell.focus_handle.focus(window, cx);
            shell.restore_palette_focus(window, cx);
            assert_eq!(window.focused(cx), Some(composer_focus));

            shell.handle_key_down(
                &gpui::KeyDownEvent {
                    keystroke: gpui::Keystroke::parse("enter").expect("Enter key"),
                    is_held: false,
                    prefer_character_input: false,
                },
                window,
                cx,
            );
            assert!(shell.destination == AppDestination::HullConversation);
            assert!(
                shell.selected_index.is_none(),
                "chat Enter must not select a roster seat"
            );
        });
    });
}

#[gpui::test]
fn command_palette_learned_entry_focuses_scope_after_mount(test_cx: &mut gpui::TestAppContext) {
    test_cx.executor().allow_parking();
    test_cx.update(gpui_kit::init);
    test_cx.update(|cx| cx.set_global(crate::keymap::KeymapState::default()));
    let (_root, _executor, data, _seat, fixture) = super::seat_detail_focus_fixture();
    let (harness, window) = test_cx.add_window_view(move |window, cx| {
        let shell = cx.new(|cx| {
            AppShell::new(
                window,
                cx,
                crate::launch::AppLaunch {
                    data_dir: None,
                    fixture: Some(fixture),
                    capture_decision: None,
                    capture_answered: false,
                    capture_retry_proposal: false,
                    provider_usage_fixture: None,
                },
            )
        });
        shell.update(cx, |shell, _| shell.runtime_data = Some(data));
        PaletteActivationHarness { shell }
    });

    window.update(|window, cx| window.draw(cx).clear(cx));
    window.simulate_keystrokes("cmd-k");
    window.update(|_, cx| {
        let shell = harness.read(cx).shell.clone();
        shell.update(cx, |shell, _| {
            assert!(shell.palette.is_open());
            shell.palette.set_query("What Hull has learned");
            assert_eq!(
                shell.palette.selected_id(),
                Some(&crate::palette::PaletteResultId::Command(
                    crate::palette::PaletteCommandId::OpenUserModel,
                ))
            );
        });
    });
    window.simulate_keystrokes("enter");
    window.update(|window, cx| window.draw(cx).clear(cx));
    window.run_until_parked();
    let (scope, update, import) = window.update(|window, cx| {
        let shell = harness.read(cx).shell.read(cx);
        assert!(matches!(shell.destination, AppDestination::UserModel));
        assert!(!shell.palette.is_open());
        let view = shell
            .user_model_view
            .as_ref()
            .expect("Learned view mounted")
            .read(cx);
        let scope = view.scope_focus_handle_for_test();
        let (update, import) = view.update_and_import_focus_handles_for_test();
        assert!(
            window
                .focused(cx)
                .as_ref()
                .is_some_and(|focused| focused == &scope)
        );
        (scope, update, import)
    });

    for _ in 0..3 {
        window.simulate_keystrokes("tab");
    }
    window.update(|window, cx| {
        assert!(
            window
                .focused(cx)
                .as_ref()
                .is_some_and(|focused| focused == &update)
        );
    });
    window.simulate_keystrokes("tab");
    window.update(|window, cx| {
        assert!(
            window
                .focused(cx)
                .as_ref()
                .is_some_and(|focused| focused == &import)
        );
        assert!(
            !scope.is_focused(window),
            "Scope must not keep a stale focus ring"
        );
    });
}
