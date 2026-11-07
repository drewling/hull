use super::*;

#[gpui::test]
#[allow(clippy::too_many_lines)] // Keeps mounted activation and delayed completion in one focus-race regression.
fn delayed_root_recovery_does_not_restore_focus_after_navigation_away_and_back(
    test_cx: &mut gpui::TestAppContext,
) {
    use crate::shell::runtime_data::ProjectSelection;
    use crate::shell::runtime_data::RuntimeProjectData;
    use hull_core::{CommandId, ProjectId};
    use hull_runtime::{Runtime, RuntimeCommand, Store};

    test_cx.executor().allow_parking();
    test_cx.update(gpui_kit::init);
    let temp = tempfile::tempdir().expect("test project directory");
    let data_dir = temp.path().join("data");
    let project_root = temp.path().join("project-root");
    std::fs::create_dir_all(&data_dir).expect("data directory exists");
    std::fs::create_dir_all(&project_root).expect("project root exists");
    let runtime = Runtime::new(
        Store::open(temp.path().join("store.sqlite")).expect("test Store opens"),
        temp.path().join("artifacts"),
        vec![],
        vec![],
    )
    .expect("test Runtime starts");
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("test executor starts");
    let project = ProjectId::new();
    executor
        .block_on(runtime.submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "Project Home focus test".to_owned(),
            root: Some(project_root),
        }))
        .expect("test project is created");
    let runtime_data = RuntimeProjectData::for_test_with_data_dir(
        runtime,
        executor.handle().clone(),
        project,
        "Project Home focus test",
        data_dir,
    );
    let retry_runtime_data = runtime_data.clone();
    let (recovery_started_tx, recovery_started_rx) = tokio::sync::oneshot::channel();
    let (release_recovery_tx, release_recovery_rx) = tokio::sync::oneshot::channel();
    runtime_data.hold_root_recovery_for_test(recovery_started_tx, release_recovery_rx);
    let selection = ProjectSelection::new(project, CommandId::new());
    let (harness, window) = test_cx.add_window_view(move |window, cx| {
        let shell = cx.new(|cx| {
            super::AppShell::new(
                window,
                cx,
                crate::launch::AppLaunch {
                    data_dir: None,
                    fixture: Some(fixture_snapshot(AppScreen::NoSeats)),
                },
            )
        });
        shell.update(cx, |shell, cx| {
            shell.runtime_data = Some(retry_runtime_data);
            let mut home =
                crate::project_home::ProjectHomeModel::new(selection, "Project Home focus test");
            home.root_recovery_issue =
                Some(crate::shell::runtime_data::ProjectRecoveryIssue::MissingRoot);
            home.root_recovery_path = Some(std::path::PathBuf::from("/missing/project"));
            shell.project_home = Some(home);
            shell.set_destination(super::AppDestination::ProjectHome, cx);
        });
        PaletteActivationHarness { shell }
    });

    let generation = window.update(|_, cx| {
        let shell = harness.read(cx).shell.clone();
        shell.read(cx).destination_generation
    });

    window.update(|window, cx| window.draw(cx).clear(cx));
    let retry_bounds = window
        .debug_bounds("retry-project-root-recovery")
        .expect("rendered recovery retry button");
    window.simulate_click(retry_bounds.center(), gpui::Modifiers::default());
    let retry_focus = window.update(|window, cx| {
        window
            .focused(cx)
            .expect("retry button receives click focus")
    });

    executor.block_on(async {
        tokio::time::timeout(std::time::Duration::from_secs(5), recovery_started_rx)
            .await
            .expect("mounted Retry starts root recovery")
            .expect("recovery-start signal remains connected");
    });

    window.update(|window, cx| {
        let shell = harness.read(cx).shell.clone();
        shell.update(cx, |shell, _| {
            assert!(
                super::project_root_recovery::project_home_recovery_focus_context_matches(
                    shell, project, selection, generation,
                )
            );
            assert!(retry_focus.is_focused(window));
            assert!(
                super::project_root_recovery::project_home_recovery_should_restore_focus(
                    shell,
                    project,
                    selection,
                    generation,
                    retry_focus.is_focused(window),
                )
            );
        });
    });

    let conversation_bounds = window
        .debug_bounds("sidebar-hull-conversation")
        .expect("rendered persistent Hull conversation navigation row");
    window.simulate_click(conversation_bounds.center(), gpui::Modifiers::default());
    window.update(|window, cx| window.draw(cx).clear(cx));
    let conversation_focus = window.update(|window, cx| {
        window
            .focused(cx)
            .expect("Hull conversation navigation row receives focus")
    });
    window.update(|window, cx| {
        let shell = harness.read(cx).shell.clone();
        shell.update(cx, |shell, cx| {
            shell.set_destination(super::AppDestination::ProjectHome, cx);
        });
        window.draw(cx).clear(cx);
    });

    window.update(|window, _| {
        assert!(
            conversation_focus.is_focused(window),
            "the mounted Hull navigation control keeps focus when Project Home returns"
        );
    });
    let _ = release_recovery_tx.send(());
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        window.run_until_parked();
        let recovery_finished = window.update(|_, cx| {
            harness
                .read(cx)
                .shell
                .read(cx)
                .project_root_recovery_task
                .is_none()
        });
        if recovery_finished {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "mounted Retry did not finish after its recovery gate was released"
        );
        executor.block_on(async {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        });
    }

    window.update(|window, cx| {
        let shell = harness.read(cx).shell.clone();
        shell.update(cx, |shell, _| {
            assert!(
                !super::project_root_recovery::project_home_recovery_should_restore_focus(
                    shell, project, selection, generation, true,
                ),
                "navigation away and back invalidates the Retry route generation"
            );
            assert!(matches!(
                shell.destination,
                super::AppDestination::ProjectHome
            ));
            assert_eq!(shell.destination_generation, generation + 2);
            assert!(
                conversation_focus.is_focused(window),
                "late recovery must not steal focus from the user's current focus target"
            );
            assert_eq!(
                shell
                    .project_home
                    .as_ref()
                    .expect("Project Home model remains mounted")
                    .root_recovery_issue,
                None
            );
        });
    });
}

#[gpui::test]
#[allow(clippy::too_many_lines)] // Exercises the real recovery task through the mounted Retry button.
fn successful_root_recovery_restores_focus_to_project_home_title(
    test_cx: &mut gpui::TestAppContext,
) {
    use crate::shell::runtime_data::{ProjectSelection, RuntimeProjectData};
    use hull_core::{CommandId, ProjectId};
    use hull_runtime::{Runtime, RuntimeCommand, Store};

    test_cx.executor().allow_parking();
    test_cx.update(gpui_kit::init);
    let temp = tempfile::tempdir().expect("test project directory");
    let data_dir = temp.path().join("data");
    let project_root = temp.path().join("project-root");
    std::fs::create_dir_all(&data_dir).expect("data directory exists");
    std::fs::create_dir_all(&project_root).expect("project root exists");
    let runtime = Runtime::new(
        Store::open(temp.path().join("store.sqlite")).expect("test Store opens"),
        temp.path().join("artifacts"),
        vec![],
        vec![],
    )
    .expect("test Runtime starts");
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("test executor starts");
    let project = ProjectId::new();
    executor
        .block_on(runtime.submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "Project Home recovery test".to_owned(),
            root: Some(project_root.clone()),
        }))
        .expect("test project is created");
    let data = RuntimeProjectData::for_test_with_data_dir(
        runtime,
        executor.handle().clone(),
        project,
        "Project Home recovery test",
        data_dir,
    );
    let (harness, window) = test_cx.add_window_view(move |window, cx| {
        let shell = cx.new(|cx| {
            super::AppShell::new(
                window,
                cx,
                crate::launch::AppLaunch {
                    data_dir: None,
                    fixture: Some(fixture_snapshot(AppScreen::NoSeats)),
                },
            )
        });
        shell.update(cx, |shell, cx| {
            let selection = ProjectSelection::new(project, CommandId::new());
            let mut home =
                crate::project_home::ProjectHomeModel::new(selection, "Project Home recovery test");
            home.root_recovery_issue =
                Some(crate::shell::runtime_data::ProjectRecoveryIssue::MissingRoot);
            home.root_recovery_path = Some(project_root);
            shell.project_home = Some(home);
            shell.runtime_data = Some(data);
            shell.set_destination(super::AppDestination::ProjectHome, cx);
        });
        PaletteActivationHarness { shell }
    });

    window.update(|window, cx| window.draw(cx).clear(cx));
    let retry_bounds = window
        .debug_bounds("retry-project-root-recovery")
        .expect("rendered recovery retry button");
    window.simulate_click(retry_bounds.center(), gpui::Modifiers::default());
    let retry_focus = window.update(|window, cx| {
        window
            .focused(cx)
            .expect("retry button receives click focus")
    });
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        executor.block_on(async {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        });
        window.run_until_parked();
        let recovery_finished = window.update(|_, cx| {
            harness
                .read(cx)
                .shell
                .read(cx)
                .project_root_recovery_task
                .is_none()
        });
        if recovery_finished {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "mounted Retry did not finish project root recovery"
        );
    }
    window.update(|window, cx| {
        let shell = harness.read(cx).shell.read(cx);
        let home = shell.project_home.as_ref().expect("Project Home model");
        assert_eq!(home.root_recovery_issue, None);
        assert!(
            shell.project_home_title_focus.is_focused(window),
            "successful recovery returns focus from the actual Retry button to the title"
        );
        assert!(!retry_focus.is_focused(window));
    });
}

#[gpui::test]
fn pathless_missing_root_renders_notice_without_retry(test_cx: &mut gpui::TestAppContext) {
    use crate::project_home::ProjectHomeModel;
    use crate::shell::runtime_data::{ProjectRecoveryIssue, ProjectSelection, RuntimeProjectData};
    use hull_core::{CommandId, ProjectId};
    use hull_runtime::{Runtime, RuntimeCommand, Store};

    test_cx.executor().allow_parking();
    test_cx.update(gpui_kit::init);
    let temp = tempfile::tempdir().expect("test project directory");
    let data_dir = temp.path().join("data");
    std::fs::create_dir_all(&data_dir).expect("data directory exists");
    let runtime = Runtime::new(
        Store::open(temp.path().join("store.sqlite")).expect("test Store opens"),
        temp.path().join("artifacts"),
        vec![],
        vec![],
    )
    .expect("test Runtime starts");
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("test executor starts");
    let project = ProjectId::new();
    executor
        .block_on(runtime.submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "Rootless project".to_owned(),
            root: None,
        }))
        .expect("rootless project is created");
    let data = RuntimeProjectData::for_test_with_data_dir(
        runtime,
        executor.handle().clone(),
        project,
        "Rootless project",
        data_dir,
    );
    let selection = ProjectSelection::new(project, CommandId::new());
    let (harness, window) = test_cx.add_window_view(move |window, cx| {
        let shell = cx.new(|cx| {
            super::AppShell::new(
                window,
                cx,
                crate::launch::AppLaunch {
                    data_dir: None,
                    fixture: Some(fixture_snapshot(AppScreen::NoSeats)),
                },
            )
        });
        shell.update(cx, |shell, cx| {
            shell.runtime_data = Some(data);
            shell.project_items = vec![hull_runtime::ProjectListItem {
                id: project,
                name: "Rootless project".to_owned(),
                root: None,
                created_at: None,
                order: 0,
                archived_at: None,
            }];
            shell.project_list_loading = false;
            let mut home = ProjectHomeModel::new(selection, "Rootless project");
            home.root_recovery_issue = Some(ProjectRecoveryIssue::MissingRoot);
            assert!(home.root_recovery_path.is_none());
            shell.project_home = Some(home);
            shell.set_destination(super::AppDestination::ProjectHome, cx);
        });
        PaletteActivationHarness { shell }
    });

    window.update(|window, cx| window.draw(cx).clear(cx));
    assert!(
        window
            .debug_bounds("project-root-missing-path-notice")
            .is_some(),
        "Project Home shows the missing-folder notice without a saved path"
    );
    assert!(
        window.debug_bounds("project-root-sidebar-status").is_some(),
        "the team sidebar exposes the missing project root"
    );
    assert!(
        window.debug_bounds("retry-project-root-recovery").is_none(),
        "a retry action is not shown when there is no folder path to check"
    );
    drop(harness);
}
