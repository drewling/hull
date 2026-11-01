use super::project_home_rendering::project_home_activity_label;
use super::sidebar_rendering::sidebar_seats_for_unconfirmed_status;
use super::{
    selected_seat_position, selected_seat_unavailability,
};
use crate::fixtures::{AppScreen, AppSeat, AppSeatStatus, fixture_snapshot};
use gpui::{
    AppContext as _, FocusHandle, InteractiveElement, IntoElement, ParentElement, Render, Styled,
    px, size,
};

#[path = "tests/focus_navigation.rs"]
mod focus_navigation;

#[path = "tests/keymap_dispatch.rs"]
mod keymap_dispatch;

#[path = "tests/hull_navigation.rs"]
mod hull_navigation;

struct PaletteActivationHarness {
    shell: gpui::Entity<super::AppShell>,
}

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
                    capture_decision: None,
                    capture_answered: false,
                    capture_retry_proposal: false,
                    provider_usage_fixture: None,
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
                    capture_decision: None,
                    capture_answered: false,
                    capture_retry_proposal: false,
                    provider_usage_fixture: None,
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



fn new_shortcuts_shell(
    window: &mut gpui::Window,
    cx: &mut gpui::Context<PaletteActivationHarness>,
) -> gpui::Entity<super::AppShell> {
    cx.new(|cx| {
        super::AppShell::new(
            window,
            cx,
            crate::launch::AppLaunch {
                data_dir: None,
                fixture: Some(fixture_snapshot(AppScreen::NoSeats)),
                capture_decision: None,
                capture_answered: false,
                capture_retry_proposal: false,
                provider_usage_fixture: None,
            },
        )
    })
}

impl Render for PaletteActivationHarness {
    fn render(&mut self, _: &mut gpui::Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
        gpui::div().size_full().child(self.shell.clone())
    }
}






#[gpui::test]
fn escape_dismisses_import_notice_after_palette_and_sidebar_overlay(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.update(gpui_kit::init);
    let (harness, window) = test_cx.add_window_view(|window, cx| {
        let shell = cx.new(|cx| {
            super::AppShell::new(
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
        PaletteActivationHarness { shell }
    });
    window.simulate_resize(size(px(760.), px(480.)));
    window.run_until_parked();

    window.update(|window, cx| {
        let shell = harness.read(cx).shell.clone();
        shell.update(cx, |shell, cx| {
            shell.portable_import_notice = Some(super::PortableImportNotice {
                message: "Could not import this folder".to_owned(),
                choose_folder: true,
            });
            shell.palette.open();
            shell.focus_handle.focus(window, cx);
        });
        window.draw(cx).clear(cx);
    });
    window.simulate_keystrokes("escape");
    window.update(|_, cx| {
        let shell = harness.read(cx).shell.read(cx);
        assert!(!shell.palette.is_open());
        assert!(shell.portable_import_notice.is_some());
    });

    window.update(|window, cx| {
        let shell = harness.read(cx).shell.clone();
        shell.update(cx, |shell, cx| {
            shell.toggle_sidebar_overlay(window, true, cx);
        });
    });
    window.run_until_parked();
    window.update(|window, cx| {
        let shell = harness.read(cx).shell.read(cx);
        assert!(shell.overlay_focus_handle.is_focused(window));
    });
    window.simulate_keystrokes("escape");
    window.update(|_, cx| {
        let shell = harness.read(cx).shell.read(cx);
        assert!(!shell.ui.roster.sidebar_overlay);
        assert!(shell.portable_import_notice.is_some());
    });

    window.simulate_keystrokes("escape");
    window.update(|_, cx| {
        assert!(
            harness
                .read(cx)
                .shell
                .read(cx)
                .portable_import_notice
                .is_none()
        );
    });

    for destination in [
        super::AppDestination::Inbox,
        super::AppDestination::HullConversation,
    ] {
        window.update(|window, cx| {
            let shell = harness.read(cx).shell.clone();
            shell.update(cx, |shell, cx| {
                shell.destination = destination;
                shell.portable_import_notice = Some(super::PortableImportNotice {
                    message: "Could not import this folder".to_owned(),
                    choose_folder: true,
                });
                shell.focus_handle.focus(window, cx);
            });
        });
        window.simulate_keystrokes("escape");
        window.update(|_, cx| {
            assert!(
                harness
                    .read(cx)
                    .shell
                    .read(cx)
                    .portable_import_notice
                    .is_none()
            );
        });
    }
}

#[gpui::test]
#[allow(
    clippy::too_many_lines,
    reason = "Shares one mounted shell to verify detail and voice Escape priority over import notices."
)]
fn inbox_detail_and_voice_consume_escape_before_import_notice(test_cx: &mut gpui::TestAppContext) {
    use crate::shell::runtime_data::RuntimeProjectData;
    use hull_core::{CommandId, ProjectId};
    use hull_runtime::{DecisionInboxFilter, Runtime, RuntimeCommand, Store};

    test_cx.executor().allow_parking();
    test_cx.update(gpui_kit::init);
    test_cx.update(|cx| cx.set_global(crate::keymap::KeymapState::default()));

    let root = tempfile::tempdir().expect("test data directory");
    let project = ProjectId::new();
    let runtime = Runtime::new(
        Store::open(root.path().join("inbox-import-notice.sqlite")).expect("test store"),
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
            name: "Inbox import notice test".into(),
            root: Some(root.path().to_owned()),
        }))
        .expect("test project");
    let data = RuntimeProjectData::for_test(
        runtime,
        executor.handle().clone(),
        project,
        "Inbox import notice test",
    );
    let (harness, window) = test_cx.add_window_view(move |window, cx| {
        let shell = cx.new(|cx| {
            super::AppShell::new(
                window,
                cx,
                crate::launch::AppLaunch {
                    data_dir: None,
                    fixture: Some(fixture_snapshot(AppScreen::NoSeats)),
                    capture_decision: None,
                    capture_answered: false,
                    capture_retry_proposal: false,
                    provider_usage_fixture: None,
                },
            )
        });
        let inbox = cx.new(|cx| {
            crate::decisions_view::DecisionsView::new(
                data,
                DecisionInboxFilter::WaitingOnYou,
                false,
                window,
                cx,
            )
        });
        inbox.update(cx, |inbox, cx| inbox.open_detail_for_test(window, cx));
        shell.update(cx, |shell, _| {
            shell.destination = super::AppDestination::Inbox;
            shell.inbox = Some(inbox.clone());
            shell.portable_import_notice = Some(super::PortableImportNotice {
                message: "Could not import this folder".to_owned(),
                choose_folder: true,
            });
        });
        PaletteActivationHarness { shell }
    });

    window.update(|window, cx| window.draw(cx).clear(cx));
    window.simulate_keystrokes("escape");
    window.update(|_, cx| {
        let shell = harness.read(cx).shell.read(cx);
        assert!(
            !shell
                .inbox
                .as_ref()
                .expect("mounted inbox")
                .read(cx)
                .shell_should_defer_escape()
        );
        assert!(shell.portable_import_notice.is_some());
    });

    window.simulate_keystrokes("escape");
    window.update(|_, cx| {
        assert!(
            harness
                .read(cx)
                .shell
                .read(cx)
                .portable_import_notice
                .is_none()
        );
    });

    window.simulate_resize(size(px(1280.), px(900.)));
    for recording in [false, true] {
        let cancellation = window.update(|window, cx| {
            let shell = harness.read(cx).shell.clone();
            let inbox = shell.read(cx).inbox.clone().expect("mounted inbox");
            shell.update(cx, |shell, cx| {
                shell.portable_import_notice = Some(super::PortableImportNotice {
                    message: "Keep this notice while cancelling voice".to_owned(),
                    choose_folder: true,
                });
                cx.notify();
            });
            inbox.update(cx, |inbox, cx| {
                inbox.seed_active_voice_for_escape_test(project, recording, window, cx)
            })
        });
        window.update(|window, cx| window.draw(cx).clear(cx));
        window.simulate_keystrokes("escape");
        window.update(|_, cx| {
            assert!(
                cancellation.is_cancelled(),
                "Escape must cancel active voice"
            );
            assert!(
                harness
                    .read(cx)
                    .shell
                    .read(cx)
                    .portable_import_notice
                    .is_some(),
                "voice cancellation must not dismiss the import notice"
            );
        });
        window.simulate_keystrokes("escape");
        window.update(|_, cx| {
            assert!(
                harness
                    .read(cx)
                    .shell
                    .read(cx)
                    .portable_import_notice
                    .is_none()
            );
        });
    }
}

#[gpui::test]
fn add_project_picker_cancellation_leaves_project_state_unchanged(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.update(gpui_kit::init);
    let (harness, window) = test_cx.add_window_view(|window, cx| PaletteActivationHarness {
        shell: cx.new(|cx| {
            super::AppShell::new(
                window,
                cx,
                crate::launch::AppLaunch {
                    data_dir: None,
                    fixture: Some(fixture_snapshot(AppScreen::NoSeats)),
                    capture_decision: None,
                    capture_answered: false,
                    capture_retry_proposal: false,
                    provider_usage_fixture: None,
                },
            )
        }),
    });

    window.update(|_, cx| {
        let shell = harness.read(cx).shell.clone();
        shell.update(cx, super::AppShell::create_project_from_picker);
    });

    assert!(window.did_prompt_for_paths());
    window.simulate_path_prompt_response(|options| {
        assert!(!options.files);
        assert!(options.directories);
        assert!(!options.multiple);
        None
    });
    window.run_until_parked();
    window.update(|_, cx| {
        let shell = harness.read(cx).shell.read(cx);
        assert!(shell.project_picker_task.is_none());
        assert!(shell.project_command_task.is_none());
        assert!(shell.project_notice.is_none());
    });
}



























#[gpui::test]
fn toggle_sidebar_dispatch_matches_full_custom_chords(test_cx: &mut gpui::TestAppContext) {
    test_cx.update(gpui_kit::init);
    let keymap_dir = tempfile::tempdir().expect("isolated keymap directory");
    let mut keymap = crate::keymap::KeymapState::with_path(keymap_dir.path().join("keymap.json"));
    keymap
        .set(
            crate::keymap::ActionId::ToggleSidebar,
            Some("ctrl-b".to_owned()),
        )
        .expect("bind Control-B");
    test_cx.update(|cx| cx.set_global(keymap.clone()));
    let (harness, window) = test_cx.add_window_view(|window, cx| PaletteActivationHarness {
        shell: cx.new(|cx| {
            super::AppShell::new(
                window,
                cx,
                crate::launch::AppLaunch {
                    data_dir: None,
                    fixture: Some(fixture_snapshot(AppScreen::Populated)),
                    provider_usage_fixture: None,
                    capture_decision: None,
                    capture_answered: false,
                    capture_retry_proposal: false,
                },
            )
        }),
    });

    window.update(|window, cx| {
        let shell = harness.read(cx).shell.clone();
        shell.update(cx, |shell, cx| shell.focus_handle.focus(window, cx));
    });
    let initial = window.update(|_, cx| {
        let shell = harness.read(cx).shell.read(cx);
        (
            shell.ui.roster.sidebar_overlay,
            shell.ui.roster.wide_sidebar_visibility,
        )
    });

    window.simulate_keystrokes("ctrl-b");
    let after_control = window.update(|_, cx| {
        let shell = harness.read(cx).shell.read(cx);
        (
            shell.ui.roster.sidebar_overlay,
            shell.ui.roster.wide_sidebar_visibility,
        )
    });
    assert_ne!(after_control, initial);

    keymap
        .set(
            crate::keymap::ActionId::ToggleSidebar,
            Some("alt-b".to_owned()),
        )
        .expect("bind Alt-B");
    window.update(|_, cx| cx.set_global(keymap));
    window.simulate_keystrokes("alt-b");
    let after_alt = window.update(|_, cx| {
        let shell = harness.read(cx).shell.read(cx);
        (
            shell.ui.roster.sidebar_overlay,
            shell.ui.roster.wide_sidebar_visibility,
        )
    });
    assert_eq!(after_alt, initial);
}



#[gpui::test]
fn rendered_shortcut_conflict_waits_for_choice_then_swaps_dispatch(
    test_cx: &mut gpui::TestAppContext,
) {
    let directory = tempfile::tempdir().expect("isolated keymap directory");
    let path = directory.path().join("keymap.json");
    let mut initial = crate::keymap::KeymapState::with_path(path.clone());
    initial
        .set(
            crate::keymap::ActionId::ToggleSidebar,
            Some("secondary-p".to_owned()),
        )
        .expect("seed the current Toggle Sidebar binding");
    let saved_before_conflict = std::fs::read(&path).expect("seeded keymap is saved");
    test_cx.update(gpui_kit::init);
    test_cx.update(|cx| {
        cx.set_global(crate::keymap::KeymapState::load_from_path(path.clone()));
    });
    let (harness, window) = test_cx.add_window_view(|window, cx| PaletteActivationHarness {
        shell: new_shortcuts_shell(window, cx),
    });

    window.simulate_keystrokes("cmd-,");
    window.update(|window, cx| window.draw(cx).clear(cx));
    assert!(
        window.update(|_, cx| {
            harness.read(cx).shell.read(cx).destination == super::AppDestination::Settings
        }),
        "the real Settings key dispatch opens Settings"
    );
    let chip = window
        .debug_bounds("shortcut-chip-toggle_sidebar")
        .expect("Toggle Sidebar has a rendered key field");
    window.simulate_click(chip.center(), gpui::Modifiers::default());
    window.simulate_keystrokes("cmd-k");
    window.update(|window, cx| window.draw(cx).clear(cx));
    assert!(
        window
            .debug_bounds("shortcut-conflict-swap-toggle_sidebar")
            .is_some()
    );
    assert!(
        window
            .debug_bounds("shortcut-conflict-cancel-toggle_sidebar")
            .is_some()
    );
    assert_eq!(std::fs::read(&path).unwrap(), saved_before_conflict);

    let cancel = window
        .debug_bounds("shortcut-conflict-cancel-toggle_sidebar")
        .expect("the pending conflict offers Cancel");
    window.simulate_click(cancel.center(), gpui::Modifiers::default());
    window.update(|window, cx| window.draw(cx).clear(cx));
    assert!(
        window
            .debug_bounds("shortcut-conflict-swap-toggle_sidebar")
            .is_none()
    );
    assert_eq!(std::fs::read(&path).unwrap(), saved_before_conflict);

    let chip = window
        .debug_bounds("shortcut-chip-toggle_sidebar")
        .expect("the key field remains available after cancel");
    window.simulate_click(chip.center(), gpui::Modifiers::default());
    window.simulate_keystrokes("cmd-k");
    window.update(|window, cx| window.draw(cx).clear(cx));
    let swap = window
        .debug_bounds("shortcut-conflict-swap-toggle_sidebar")
        .expect("the pending conflict offers Swap");
    window.simulate_click(swap.center(), gpui::Modifiers::default());
    window.update(|window, cx| window.draw(cx).clear(cx));

    let state = window.update(|_, cx| cx.global::<crate::keymap::KeymapState>().clone());
    assert_eq!(
        state.chord(crate::keymap::ActionId::ToggleSidebar),
        Some("secondary-k")
    );
    assert_eq!(
        state.chord(crate::keymap::ActionId::OpenCommandPalette),
        Some("secondary-p")
    );
    let reloaded = crate::keymap::KeymapState::load_from_path(path);
    assert_eq!(
        reloaded.chord(crate::keymap::ActionId::ToggleSidebar),
        Some("secondary-k")
    );
    assert_eq!(
        reloaded.chord(crate::keymap::ActionId::OpenCommandPalette),
        Some("secondary-p")
    );

    window.simulate_keystrokes("cmd-k");
    let palette_stays_closed =
        window.update(|_, cx| !harness.read(cx).shell.read(cx).palette.is_open());
    assert!(
        palette_stays_closed,
        "the rebound chord no longer opens the palette"
    );
    window.simulate_keystrokes("cmd-p");
    assert!(window.update(|_, cx| harness.read(cx).shell.read(cx).palette.is_open()));
}

fn tab_until_focused(window: &mut gpui::VisualTestContext, focus: &FocusHandle, label: &str) {
    let mut path = vec![window.update(|window, cx| format!("{:?}", window.focused(cx)))];
    for _ in 0..128 {
        window.simulate_keystrokes("tab");
        let current = window.update(|window, cx| format!("{:?}", window.focused(cx)));
        let focused = window.update(|window, _| focus.is_focused(window));
        if focused {
            return;
        }
        if path.last() != Some(&current) {
            path.push(current);
        }
    }
    panic!("Tab did not reach {label}; focused-handle path: {path:?}");
}

#[gpui::test]
fn rendered_shortcut_conflict_choices_are_reachable_by_keyboard(
    test_cx: &mut gpui::TestAppContext,
) {
    let directory = tempfile::tempdir().expect("isolated keymap directory");
    let path = directory.path().join("keymap.json");
    let mut initial = crate::keymap::KeymapState::with_path(path.clone());
    initial
        .set(
            crate::keymap::ActionId::ToggleSidebar,
            Some("secondary-p".to_owned()),
        )
        .expect("seed the current Toggle Sidebar binding");
    let saved_before_conflict = std::fs::read(&path).expect("seeded keymap is saved");
    test_cx.update(gpui_kit::init);
    test_cx.update(|cx| cx.set_global(crate::keymap::KeymapState::load_from_path(path.clone())));
    let (harness, window) = test_cx.add_window_view(|window, cx| PaletteActivationHarness {
        shell: new_shortcuts_shell(window, cx),
    });

    window.simulate_keystrokes("cmd-,");
    window.update(|window, cx| window.draw(cx).clear(cx));
    window.simulate_input("Toggle sidebar");
    let chip = window
        .debug_bounds("shortcut-chip-toggle_sidebar")
        .expect("filtered Toggle Sidebar key field is rendered");
    window.simulate_click(chip.center(), gpui::Modifiers::default());
    window.simulate_keystrokes("cmd-k");
    window.update(|window, cx| window.draw(cx).clear(cx));
    assert!(
        window
            .debug_bounds("shortcut-conflict-swap-toggle_sidebar")
            .is_some()
    );
    assert_eq!(std::fs::read(&path).unwrap(), saved_before_conflict);

    let (swap_focus, cancel_focus) = window.update(|_, cx| {
        let shell = harness.read(cx).shell.read(cx);
        shell
            .shortcuts_view
            .as_ref()
            .expect("Settings owns the Shortcuts view")
            .read(cx)
            .conflict_focus_handles()
    });
    tab_until_focused(window, &swap_focus, "Swap");
    tab_until_focused(window, &cancel_focus, "Cancel after Swap");
    window.simulate_keystrokes("shift-tab");
    assert!(window.update(|window, _| swap_focus.is_focused(window)));
    window.simulate_keystrokes("tab");
    assert!(window.update(|window, _| cancel_focus.is_focused(window)));
    window.simulate_keystrokes("enter");
    window.update(|window, cx| window.draw(cx).clear(cx));
    assert!(
        window
            .debug_bounds("shortcut-conflict-swap-toggle_sidebar")
            .is_none(),
        "Enter on focused Cancel cancels instead of bubbling into Swap"
    );
    assert_eq!(std::fs::read(&path).unwrap(), saved_before_conflict);

    let chip = window
        .debug_bounds("shortcut-chip-toggle_sidebar")
        .expect("Toggle Sidebar remains available after keyboard cancel");
    window.simulate_click(chip.center(), gpui::Modifiers::default());
    window.simulate_keystrokes("cmd-k");
    window.update(|window, cx| window.draw(cx).clear(cx));
    tab_until_focused(window, &cancel_focus, "Cancel for Space activation");
    window.simulate_keystrokes("space");
    window.update(|window, cx| window.draw(cx).clear(cx));
    assert!(
        window
            .debug_bounds("shortcut-conflict-swap-toggle_sidebar")
            .is_none(),
        "Space on focused Cancel cancels instead of swapping"
    );
    assert_eq!(std::fs::read(&path).unwrap(), saved_before_conflict);

    let chip = window
        .debug_bounds("shortcut-chip-toggle_sidebar")
        .expect("Toggle Sidebar remains available after Space cancel");
    window.simulate_click(chip.center(), gpui::Modifiers::default());
    window.simulate_keystrokes("cmd-k");
    window.update(|window, cx| window.draw(cx).clear(cx));
    window.simulate_keystrokes("enter");
    window.update(|window, cx| window.draw(cx).clear(cx));
    assert!(
        window
            .debug_bounds("shortcut-conflict-swap-toggle_sidebar")
            .is_none()
    );
    assert_eq!(
        window.update(|_, cx| cx
            .global::<crate::keymap::KeymapState>()
            .chord(crate::keymap::ActionId::ToggleSidebar)
            .map(str::to_owned)),
        Some("secondary-k".to_owned())
    );
    assert_eq!(
        window.update(|_, cx| cx
            .global::<crate::keymap::KeymapState>()
            .chord(crate::keymap::ActionId::OpenCommandPalette)
            .map(str::to_owned)),
        Some("secondary-p".to_owned())
    );
    let saved_after_swap = std::fs::read(&path).expect("keyboard swap is persisted");
    assert_ne!(saved_after_swap, saved_before_conflict);
}

#[gpui::test]
fn rendered_shortcut_activation_targets_the_tab_focused_chip(test_cx: &mut gpui::TestAppContext) {
    let directory = tempfile::tempdir().expect("isolated keymap directory");
    let path = directory.path().join("keymap.json");
    test_cx.update(gpui_kit::init);
    test_cx.update(|cx| {
        cx.set_global(crate::keymap::KeymapState::with_path(path.clone()));
    });
    let (harness, window) = test_cx.add_window_view(|window, cx| PaletteActivationHarness {
        shell: new_shortcuts_shell(window, cx),
    });
    window.update(|window, _| window.resize(gpui::size(gpui::px(1200.), gpui::px(800.))));

    window.simulate_keystrokes("cmd-,");
    window.update(|window, cx| window.draw(cx).clear(cx));
    assert!(window.update(|_, cx| {
        harness.read(cx).shell.read(cx).destination == super::AppDestination::Settings
    }));
    let focus_filter = |window: &mut gpui::Window, cx: &mut gpui::App| {
        let shell = harness.read(cx).shell.clone();
        shell.update(cx, |shell, cx| {
            if let Some(view) = shell.shortcuts_view.as_ref() {
                view.update(cx, |view, cx| view.focus_filter(window, cx));
            }
        });
    };
    window.update(|window, cx| focus_filter(window, cx));
    assert!(window.update(|window, cx| {
        let shortcuts = harness.read(cx).shell.read(cx).shortcuts_view.clone();
        shortcuts.is_some_and(|view| view.update(cx, |view, cx| view.filter_has_focus(window, cx)))
    }));
    window.update(|window, cx| window.draw(cx).clear(cx));

    let first_action = crate::keymap::ACTION_BINDINGS[0].id;
    for (action, activation, recording_key, expected_chord) in [
        (
            crate::keymap::ACTION_BINDINGS[1].id,
            "enter",
            "cmd-alt-shift-z",
            "secondary-alt-shift-z",
        ),
        (
            crate::keymap::ACTION_BINDINGS[2].id,
            "space",
            "cmd-alt-shift-x",
            "secondary-alt-shift-x",
        ),
    ] {
        assert_ne!(action, first_action, "the focused chip must not be first");
        let first_chord_before = window.update(|_, cx| {
            cx.global::<crate::keymap::KeymapState>()
                .chord(first_action)
                .map(str::to_owned)
        });
        let chip_focus = window.update(|_, cx| {
            harness
                .read(cx)
                .shell
                .read(cx)
                .shortcuts_view
                .as_ref()
                .expect("Settings owns the Shortcuts view")
                .read(cx)
                .chip_focus_handle(action)
                .expect("the action has a focusable shortcut chip")
        });
        window.update(|window, cx| focus_filter(window, cx));
        tab_until_focused(window, &chip_focus, "the selected shortcut chip");
        assert!(window.update(|window, _| chip_focus.is_focused(window)));

        window.simulate_keystrokes(activation);
        window.simulate_keystrokes(recording_key);
        window.update(|window, cx| window.draw(cx).clear(cx));

        let (recorded_chord, first_chord_after) = window.update(|_, cx| {
            let keymap = cx.global::<crate::keymap::KeymapState>();
            (
                keymap.chord(action).map(str::to_owned),
                keymap.chord(first_action).map(str::to_owned),
            )
        });
        assert_eq!(recorded_chord.as_deref(), Some(expected_chord));
        assert_eq!(first_chord_after, first_chord_before);
    }
}

#[gpui::test]
fn rendered_shortcut_recording_cancels_clears_and_stops_on_click_away(
    test_cx: &mut gpui::TestAppContext,
) {
    let directory = tempfile::tempdir().expect("isolated keymap directory");
    let path = directory.path().join("keymap.json");
    let mut initial = crate::keymap::KeymapState::with_path(path.clone());
    initial
        .set(
            crate::keymap::ActionId::ToggleSidebar,
            Some("secondary-p".to_owned()),
        )
        .expect("seed the existing binding");
    let saved_initial = std::fs::read(&path).expect("seeded keymap is saved");
    test_cx.update(gpui_kit::init);
    test_cx.update(|cx| {
        cx.set_global(crate::keymap::KeymapState::load_from_path(path.clone()));
    });
    let (_harness, window) = test_cx.add_window_view(|window, cx| PaletteActivationHarness {
        shell: new_shortcuts_shell(window, cx),
    });

    window.simulate_keystrokes("cmd-,");
    window.update(|window, cx| window.draw(cx).clear(cx));
    let chip = window.debug_bounds("shortcut-chip-toggle_sidebar").unwrap();
    window.simulate_click(chip.center(), gpui::Modifiers::default());
    window.simulate_keystrokes("escape");
    assert_eq!(std::fs::read(&path).unwrap(), saved_initial);
    assert_eq!(
        crate::keymap::KeymapState::load_from_path(path.clone())
            .chord(crate::keymap::ActionId::ToggleSidebar),
        Some("secondary-p")
    );

    let chip = window.debug_bounds("shortcut-chip-toggle_sidebar").unwrap();
    window.simulate_click(chip.center(), gpui::Modifiers::default());
    window.simulate_keystrokes("backspace");
    assert_eq!(
        crate::keymap::KeymapState::load_from_path(path.clone())
            .chord(crate::keymap::ActionId::ToggleSidebar),
        None
    );

    let chip = window.debug_bounds("shortcut-chip-toggle_sidebar").unwrap();
    window.simulate_click(chip.center(), gpui::Modifiers::default());
    window.simulate_click(
        gpui::point(gpui::px(12.), gpui::px(300.)),
        gpui::Modifiers::default(),
    );
    window.simulate_keystrokes("z");
    assert_eq!(
        crate::keymap::KeymapState::load_from_path(path)
            .chord(crate::keymap::ActionId::ToggleSidebar),
        None,
        "a key typed after clicking away must not become the binding"
    );
}

#[gpui::test]
fn rendered_shortcut_recording_preserves_tab_traversal_and_accepts_modified_tab(
    test_cx: &mut gpui::TestAppContext,
) {
    let directory = tempfile::tempdir().expect("isolated keymap directory");
    let path = directory.path().join("keymap.json");
    test_cx.update(gpui_kit::init);
    test_cx.update(|cx| cx.set_global(crate::keymap::KeymapState::with_path(path)));
    let (harness, window) = test_cx.add_window_view(|window, cx| PaletteActivationHarness {
        shell: new_shortcuts_shell(window, cx),
    });

    window.simulate_keystrokes("cmd-,");
    window.update(|window, cx| window.draw(cx).clear(cx));
    let chip = window
        .debug_bounds("shortcut-chip-toggle_sidebar")
        .expect("Toggle Sidebar has a rendered key field");
    window.simulate_click(chip.center(), gpui::Modifiers::default());
    window.simulate_keystrokes("ctrl-tab");

    assert_eq!(
        window.update(|_, cx| cx
            .global::<crate::keymap::KeymapState>()
            .chord(crate::keymap::ActionId::ToggleSidebar)
            .map(str::to_owned)),
        Some("ctrl-tab".to_owned())
    );

    let chip = window
        .debug_bounds("shortcut-chip-toggle_sidebar")
        .expect("Toggle Sidebar has a rendered key field");
    window.simulate_click(chip.center(), gpui::Modifiers::default());
    window.simulate_keystrokes("escape");
    let focused_before_tab = window.update(|window, cx| format!("{:?}", window.focused(cx)));
    window.simulate_keystrokes("tab");
    let normal_tab_focus = window.update(|window, cx| format!("{:?}", window.focused(cx)));
    assert_ne!(normal_tab_focus, focused_before_tab);

    let chip = window
        .debug_bounds("shortcut-chip-toggle_sidebar")
        .expect("Toggle Sidebar has a rendered key field");
    window.simulate_click(chip.center(), gpui::Modifiers::default());
    window.simulate_keystrokes("tab");
    let (recording, focused_after_tab) = window.update(|window, cx| {
        let shell = harness.read(cx).shell.read(cx);
        let shortcuts = shell
            .shortcuts_view
            .as_ref()
            .expect("Settings owns the Shortcuts view");
        (
            shortcuts.read(cx).is_recording(),
            format!("{:?}", window.focused(cx)),
        )
    });
    assert!(!recording, "Tab cancels recording");
    assert_eq!(
        focused_after_tab, normal_tab_focus,
        "Tab during recording follows normal forward traversal"
    );
    assert_eq!(
        window.update(|_, cx| cx
            .global::<crate::keymap::KeymapState>()
            .chord(crate::keymap::ActionId::ToggleSidebar)
            .map(str::to_owned)),
        Some("ctrl-tab".to_owned()),
        "Tab does not replace the saved binding"
    );

    let chip = window
        .debug_bounds("shortcut-chip-toggle_sidebar")
        .expect("Toggle Sidebar has a rendered key field");
    window.simulate_click(chip.center(), gpui::Modifiers::default());
    window.simulate_keystrokes("escape");
    let focused_before_shift_tab = window.update(|window, cx| format!("{:?}", window.focused(cx)));
    window.simulate_keystrokes("shift-tab");
    let normal_shift_tab_focus = window.update(|window, cx| format!("{:?}", window.focused(cx)));
    assert_ne!(normal_shift_tab_focus, focused_before_shift_tab);

    let chip = window
        .debug_bounds("shortcut-chip-toggle_sidebar")
        .expect("Toggle Sidebar has a rendered key field");
    window.simulate_click(chip.center(), gpui::Modifiers::default());
    window.simulate_keystrokes("shift-tab");
    let (recording, focused_after_shift_tab) = window.update(|window, cx| {
        let shell = harness.read(cx).shell.read(cx);
        let shortcuts = shell
            .shortcuts_view
            .as_ref()
            .expect("Settings owns the Shortcuts view");
        (
            shortcuts.read(cx).is_recording(),
            format!("{:?}", window.focused(cx)),
        )
    });
    assert!(!recording, "Shift-Tab cancels recording");
    assert_eq!(
        focused_after_shift_tab, normal_shift_tab_focus,
        "Shift-Tab during recording follows normal backward traversal"
    );
    assert_eq!(
        window.update(|_, cx| cx
            .global::<crate::keymap::KeymapState>()
            .chord(crate::keymap::ActionId::ToggleSidebar)
            .map(str::to_owned)),
        Some("ctrl-tab".to_owned()),
        "Shift-Tab does not replace the saved binding"
    );
}

#[gpui::test]
fn rendered_shortcut_reset_and_row_undo_persist_across_reload(test_cx: &mut gpui::TestAppContext) {
    let directory = tempfile::tempdir().expect("isolated keymap directory");
    let path = directory.path().join("keymap.json");
    let mut initial = crate::keymap::KeymapState::with_path(path.clone());
    initial
        .set(
            crate::keymap::ActionId::ToggleSidebar,
            Some("secondary-p".to_owned()),
        )
        .expect("seed the customized binding");
    test_cx.update(gpui_kit::init);
    test_cx.update(|cx| {
        cx.set_global(crate::keymap::KeymapState::load_from_path(path.clone()));
    });
    let (harness, window) = test_cx.add_window_view(|window, cx| PaletteActivationHarness {
        shell: new_shortcuts_shell(window, cx),
    });

    window.simulate_keystrokes("cmd-,");
    window.update(|window, cx| window.draw(cx).clear(cx));
    let reset = window
        .debug_bounds("shortcut-reset-toggle_sidebar")
        .expect("customized row exposes Reset");
    window.simulate_click(reset.center(), gpui::Modifiers::default());
    window.update(|window, cx| window.draw(cx).clear(cx));
    assert!(
        !window.update(|_, cx| {
            harness
                .read(cx)
                .shell
                .read(cx)
                .shortcuts_view
                .as_ref()
                .expect("Settings keeps the Shortcuts view")
                .read(cx)
                .is_recording()
        }),
        "Reset does not bubble into starting a new recording"
    );
    let reloaded = crate::keymap::KeymapState::load_from_path(path.clone());
    assert_eq!(
        reloaded.chord(crate::keymap::ActionId::ToggleSidebar),
        Some("secondary-\\")
    );

    let undo = window
        .debug_bounds("shortcut-undo-toggle_sidebar")
        .expect("row change exposes Undo beside that row");
    window.simulate_click(undo.center(), gpui::Modifiers::default());
    let reloaded = crate::keymap::KeymapState::load_from_path(path);
    assert_eq!(
        reloaded.chord(crate::keymap::ActionId::ToggleSidebar),
        Some("secondary-p")
    );
}







#[test]
fn started_run_selects_its_seat_after_the_roster_refresh() {
    let existing_seat = AppSeat {
        id: "existing-seat".to_owned(),
        name: "Builder".to_owned(),
        current_task: None,
        pod: None,
        status: AppSeatStatus::Idle,
        age: String::new(),
        activity_detail: String::new(),
        held: None,
    };
    let started_seat = AppSeat {
        id: "started-seat".to_owned(),
        name: "Builder 2".to_owned(),
        current_task: Some("Ship the feature".to_owned()),
        pod: None,
        status: AppSeatStatus::Running,
        age: String::new(),
        activity_detail: String::new(),
        held: None,
    };

    let first_roster = [existing_seat.clone()];
    let mut started_seat_to_select = Some("started-seat".to_owned());

    assert_eq!(
        selected_seat_position(
            &first_roster,
            &mut started_seat_to_select,
            Some("existing-seat")
        ),
        None,
        "a stale roster must not select an unrelated seat"
    );
    assert_eq!(started_seat_to_select.as_deref(), Some("started-seat"));

    let refreshed_roster = [existing_seat, started_seat];
    assert_eq!(
        selected_seat_position(
            &refreshed_roster,
            &mut started_seat_to_select,
            Some("existing-seat")
        ),
        Some(1)
    );
    assert_eq!(started_seat_to_select.as_deref(), Some("started-seat"));

    assert_eq!(
        selected_seat_position(
            &refreshed_roster,
            &mut started_seat_to_select,
            Some("existing-seat")
        ),
        Some(1)
    );

    assert_eq!(
        selected_seat_position(
            &refreshed_roster,
            &mut started_seat_to_select,
            Some("existing-seat")
        ),
        Some(1),
        "subsequent refreshes keep the newly started seat selected"
    );
}



#[test]
fn uncertain_project_sidebar_does_not_present_recorded_seat_activity_as_live() {
    let seat = AppSeat {
        id: "builder".to_owned(),
        name: "Builder".to_owned(),
        current_task: Some("Wire the terminal tab to the PTY".to_owned()),
        pod: None,
        status: AppSeatStatus::Running,
        age: "7h".to_owned(),
        activity_detail: "Active 7h".to_owned(),
        held: None,
    };

    let unconfirmed = sidebar_seats_for_unconfirmed_status(std::slice::from_ref(&seat), true, &[]);
    assert_eq!(unconfirmed[0].status, AppSeatStatus::Unknown);
    assert_eq!(unconfirmed[0].age, "");
    assert_eq!(
        unconfirmed[0].current_task.as_deref(),
        Some("Recorded task: Wire the terminal tab to the PTY")
    );
    assert_eq!(unconfirmed[0].activity_detail, "Live status unconfirmed");

    let other = AppSeat {
        id: "reviewer".to_owned(),
        name: "Reviewer".to_owned(),
        current_task: None,
        pod: None,
        status: AppSeatStatus::Running,
        age: "2m".to_owned(),
        activity_detail: "Active 2m".to_owned(),
        held: None,
    };
    let per_seat =
        sidebar_seats_for_unconfirmed_status(&[seat, other], false, &["builder".to_owned()]);
    assert_eq!(per_seat[0].status, AppSeatStatus::Unknown);
    assert_eq!(per_seat[0].age, "");
    assert_eq!(per_seat[1].status, AppSeatStatus::Running);
    assert_eq!(per_seat[1].age, "2m");
}







#[test]
fn project_home_activity_labels_distinguish_idle_new_and_unknown() {
    assert_eq!(
        project_home_activity_label(hull_core::LastActivity::NeverActive),
        "Not started yet"
    );
    assert_eq!(
        project_home_activity_label(hull_core::LastActivity::Unknown),
        ""
    );
    assert!(
        project_home_activity_label(hull_core::LastActivity::At(hull_core::Timestamp::now()))
            .starts_with("Idle since ")
    );
}





















#[test]
fn disconnected_roster_marks_every_seat_stale() {
    let snapshot = fixture_snapshot(AppScreen::Disconnected);
    assert!(!snapshot.seats.is_empty());
    assert!(
        snapshot
            .seats
            .iter()
            .all(|seat| seat.status.label() == "Stale")
    );
}





















#[test]
fn stale_seat_remains_openable_but_removed_seat_is_unavailable() {
    let populated = fixture_snapshot(AppScreen::Populated);
    let seat_id = populated.seats[0].id.as_str();
    assert_eq!(selected_seat_unavailability(&populated, seat_id), None);
    assert_eq!(
        selected_seat_unavailability(&populated, "removed-seat"),
        Some("Seat was removed")
    );

    let disconnected = fixture_snapshot(AppScreen::Disconnected);
    let stale_seat_id = disconnected.seats[0].id.as_str();
    assert_eq!(
        selected_seat_unavailability(&disconnected, stale_seat_id),
        None
    );
}
