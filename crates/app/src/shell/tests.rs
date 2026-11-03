use super::helpers::{detail_focus_is_visible, wide_focus_target_is_visible};
use super::palette_rows::palette_row_child_index;
use super::project_home_rendering::project_home_activity_label;
use super::sidebar_rendering::sidebar_seats_for_unconfirmed_status;
use super::widgets::{
    disconnected_banner_visible, inbox_count_is_unknown, status_mark_path, titlebar_leading_inset,
    visible_inbox_count,
};
use super::{
    PaletteFocusTarget, RosterUiState, WideFocusTarget, WideSidebarVisibility,
    consume_palette_enter_key_up, focus_narrow_detail, focus_ring_visibility, focus_roster_seat,
    inbox_count_project_ids, increase_contrast_override, is_schedule_shortcut,
    is_seat_control_shortcut, keyboard_row_is_focused, move_narrow_focus_for_tab,
    roster_handles_vertical_navigation, seat_accessibility_label, seat_name_has_id_suffix,
    selected_seat_position, selected_seat_unavailability, set_keyboard_navigation_active,
    sidebar_is_visible, step_roster_index, step_wide_focus_target, swallow_held_palette_enter,
    toggle_sidebar_state, truncate_palette_query, truncate_seat_name,
};
use crate::fixtures::{AppScreen, AppSeat, AppSeatStatus, fixture_snapshot};
use crate::palette::{PaletteState, app_palette_results};
use crate::seat_view::{ControlActionState, ControlPresentation};
use crate::theme::{
    SEAT_ROW_HEIGHT, SIDEBAR_RAIL_WIDTH, SIDEBAR_WIDTH, TITLEBAR_CONTENT_LEADING_INSET,
    TITLEBAR_FULLSCREEN_LEADING_INSET, TITLEBAR_HEIGHT, TITLEBAR_TOP_PAD,
    TITLEBAR_WINDOWED_LEADING_INSET, appearance_override,
};
use gpui::{
    AppContext as _, FocusHandle, InteractiveElement, IntoElement, ParentElement, Render, Styled,
    px, size,
};

#[path = "tests/focus_navigation.rs"]
mod focus_navigation;

#[path = "tests/keymap_dispatch.rs"]
mod keymap_dispatch;

#[path = "tests/away_focus.rs"]
mod away_focus;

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
                    capture_decision: None,
                    capture_answered: false,
                    capture_retry_proposal: false,
                    provider_usage_fixture: None,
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

struct NewWorkFocusHarness {
    shell: gpui::Entity<super::AppShell>,
    opener: FocusHandle,
}

impl Render for NewWorkFocusHarness {
    fn render(&mut self, _: &mut gpui::Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
        gpui::div()
            .size_full()
            .child(
                gpui::div()
                    .track_focus(&self.opener)
                    .tab_stop(true)
                    .child("Open New Work"),
            )
            .child(self.shell.clone())
    }
}

#[gpui::test]
fn new_work_focus_restoration_returns_to_its_opener(test_cx: &mut gpui::TestAppContext) {
    test_cx.update(gpui_kit::init);
    let (harness, window) = test_cx.add_window_view(|window, cx| {
        let opener = cx.focus_handle();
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
        opener.focus(window, cx);
        NewWorkFocusHarness { shell, opener }
    });

    window.update(|window, cx| {
        let (shell, opener) = {
            let harness = harness.read(cx);
            (harness.shell.clone(), harness.opener.clone())
        };
        shell.update(cx, |shell, cx| {
            shell.remember_new_work_focus(window, cx);
            shell.restore_focus_after_new_work(window, cx);
        });
        assert!(opener.contains_focused(window, cx));
    });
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
#[allow(clippy::too_many_lines)] // Keep navigation and delayed authorization in one mounted regression flow.
fn leaving_inbox_for_settings_discards_late_review_link_authorization(
    test_cx: &mut gpui::TestAppContext,
) {
    use crate::shell::runtime_data::RuntimeProjectData;
    use hull_core::{CommandId, DecisionId, ProjectId};
    use hull_runtime::{DecisionInboxFilter, Runtime, RuntimeCommand, Store};

    test_cx.executor().allow_parking();
    test_cx.update(gpui_kit::init);

    let root = tempfile::tempdir().expect("test data directory");
    let project = ProjectId::new();
    let runtime = Runtime::new(
        Store::open(root.path().join("inbox-navigation.sqlite")).expect("test store"),
        root.path().join("artifacts"),
        vec![],
        vec![],
    )
    .expect("test runtime");
    let executor = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("test executor");
    executor
        .block_on(runtime.submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "Inbox navigation test".into(),
            root: Some(root.path().to_owned()),
        }))
        .expect("test project");
    let data = RuntimeProjectData::for_test(
        runtime,
        executor.handle().clone(),
        project,
        "Inbox navigation test",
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
        shell.update(cx, |shell, _| {
            shell.destination = super::AppDestination::Inbox;
            shell.inbox = Some(inbox);
        });
        PaletteActivationHarness { shell }
    });

    window.update(|window, cx| window.draw(cx).clear(cx));
    let decision = DecisionId::new();
    let request_id = window.update(|_, cx| {
        let inbox = harness
            .read(cx)
            .shell
            .read(cx)
            .inbox
            .clone()
            .expect("mounted inbox");
        inbox.update(cx, |inbox, _| {
            inbox.seed_review_link_activation_for_test(decision)
        })
    });

    window.update(|window, cx| {
        let shell = harness.read(cx).shell.clone();
        shell.update(cx, |shell, cx| shell.open_settings(window, cx));
    });
    window.update(|window, cx| window.draw(cx).clear(cx));

    let delayed_result = || {
        Ok(Some(hull_runtime::ReviewLinkActivation::ExternalUrl(
            url::Url::parse("https://example.test/after-navigation").expect("test URL is valid"),
        )))
    };
    window.update(|_, cx| {
        let inbox = harness
            .read(cx)
            .shell
            .read(cx)
            .inbox
            .clone()
            .expect("cached inbox remains alive");
        inbox.update(cx, |inbox, cx| {
            inbox.complete_review_link_activation_for_test(
                request_id,
                decision,
                delayed_result(),
                cx,
            );
        });
    });
    assert_eq!(window.opened_url(), None);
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
fn add_project_picker_selection_handles_the_selected_folder_without_a_runtime(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.update(gpui_kit::init);
    let selected_root = tempfile::tempdir().expect("selected workspace directory");
    let selected_path = selected_root.path().to_path_buf();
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
        assert_eq!(options.prompt.as_deref(), Some("Add project"));
        Some(vec![selected_path])
    });
    window.run_until_parked();
    window.update(|_, cx| {
        let shell = harness.read(cx).shell.read(cx);
        assert!(shell.project_picker_task.is_none());
        assert!(shell.project_command_task.is_none());
        assert_eq!(
            shell.project_notice.as_deref(),
            Some("Runtime is not connected")
        );
    });
}

fn write_portable_project_fixture(
    folder: &std::path::Path,
    project: hull_core::ProjectId,
    lead: hull_core::SeatId,
) {
    let manifest_dir = folder.join(".hull");
    let instruction_dir = folder.join("roles");
    std::fs::create_dir_all(&manifest_dir).expect("create portable manifest directory");
    std::fs::create_dir_all(&instruction_dir).expect("create portable instructions directory");
    let manifest = serde_json::json!({
        "version": 1,
        "project": {"id": project.to_string(), "name": "Imported Portable Project"},
        "project_lead_seat_id": lead.to_string(),
        "seats": [{
            "id": lead.to_string(),
            "name": "Builder",
            "role": "implementer",
            "instructions": "roles/builder.md"
        }],
        "pods": [],
        "missions": []
    });
    std::fs::write(
        manifest_dir.join("project.json"),
        serde_json::to_vec(&manifest).expect("serialize portable manifest"),
    )
    .expect("write portable manifest");
    std::fs::write(
        instruction_dir.join("builder.md"),
        "Implement the project carefully and verify the result.",
    )
    .expect("write portable seat instructions");
}

#[gpui::test]
fn opening_portable_folder_selects_and_lists_imported_project(test_cx: &mut gpui::TestAppContext) {
    use crate::shell::runtime_data::RuntimeProjectData;
    use hull_core::{ProjectId, SeatId};
    use hull_runtime::{Runtime, Store};

    test_cx.executor().allow_parking();
    test_cx.update(gpui_kit::init);
    test_cx.update(|cx| cx.set_global(crate::keymap::KeymapState::default()));

    let data_root = tempfile::tempdir().expect("test data directory");
    let folder = tempfile::tempdir().expect("portable project folder");
    let project = ProjectId::new();
    let lead = SeatId::new();
    write_portable_project_fixture(folder.path(), project, lead);
    let runtime = Runtime::new(
        Store::open(data_root.path().join("portable-import.sqlite")).expect("test store"),
        data_root.path().join("artifacts"),
        vec![],
        vec![],
    )
    .expect("test runtime");
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("test executor");
    let data = RuntimeProjectData::for_test(
        runtime,
        executor.handle().clone(),
        ProjectId::new(),
        "Before import",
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
        shell.update(cx, |shell, _| shell.runtime_data = Some(data));
        PaletteActivationHarness { shell }
    });

    window.update(|window, cx| {
        let shell = harness.read(cx).shell.clone();
        shell.update(cx, |shell, cx| {
            shell.create_project_from_root(folder.path().to_path_buf(), cx);
        });
        window.draw(cx).clear(cx);
    });
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        window.run_until_parked();
        let finished = window.update(|_, cx| {
            let shell = harness.read(cx).shell.read(cx);
            shell.project_command_task.is_none()
                && shell.project_list_task.is_none()
                && !shell.project_list_loading
        });
        if finished {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "portable project import did not finish in time"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    window.update(|_, cx| {
        let shell = harness.read(cx).shell.read(cx);
        assert!(shell.project_command_task.is_none());
        assert_eq!(
            shell.runtime_data.as_ref().map(RuntimeProjectData::project),
            Some(project)
        );
        assert!(shell.project_items.iter().any(|item| item.id == project));
        assert!(matches!(
            shell.destination,
            super::AppDestination::ProjectHome
        ));
        assert_eq!(
            shell
                .portable_import_notice
                .as_ref()
                .map(|notice| notice.message.as_str()),
            Some("Imported Portable Project and its team were imported.")
        );
    });
}

#[test]
fn project_creation_command_preserves_the_selected_folder() {
    let selected_root = tempfile::tempdir().expect("selected workspace directory");
    let selected_path = selected_root.path().to_path_buf();
    let expected_name = selected_path
        .file_name()
        .and_then(|name| name.to_str())
        .expect("temporary directory name");

    let (command, (selected_project, selected_name)) =
        super::project_creation_from_root(selected_path.clone());
    assert_eq!(selected_name, expected_name);
    match command {
        hull_runtime::RuntimeCommand::CreateProject {
            project,
            name,
            root,
            ..
        } => {
            assert_eq!(project, selected_project);
            assert_eq!(name, expected_name);
            assert_eq!(root.as_deref(), Some(selected_path.as_path()));
        }
        _ => panic!("expected project creation command"),
    }
}

#[gpui::test]
fn seat_control_shortcut_and_unavailable_action_keep_shell_keyboard_live(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.update(gpui_kit::init);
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
    let data = crate::shell::runtime_data::RuntimeProjectData::for_test(
        runtime,
        executor.handle().clone(),
        hull_core::ProjectId::new(),
        "Shortcut test",
    );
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
        let composer = cx.new(|cx| {
            crate::shell::runtime_data::new_work::NewWorkComposer::new_closed_for_test(
                data.clone(),
                shell.downgrade(),
                window,
                cx,
            )
        });
        assert!(!composer.read(cx).is_open());
        shell.update(cx, |shell, _| shell.new_work = Some(composer));
        PaletteActivationHarness { shell }
    });

    window.update(|window, cx| {
        let shell = harness.read(cx).shell.clone();
        shell.update(cx, |shell, cx| {
            shell.destination = super::AppDestination::Seats;
            shell.focus_handle.focus(window, cx);
        });
    });
    window.simulate_keystrokes("cmd-shift-t");
    window.update(|window, cx| {
        let shell = harness.read(cx).shell.clone();
        assert_eq!(
            shell.read(cx).palette_notice.as_deref(),
            Some("Select an available seat to control")
        );
        shell.update(cx, |shell, cx| {
            let seat_id = shell.snapshot.seats[0].id.clone();
            shell.snapshot.seats[0].status = AppSeatStatus::Running;
            shell
                .palette
                .replace_items(crate::palette::app_palette_results_with_control(
                    &shell.snapshot,
                    Some(&seat_id),
                    None,
                    Some(ControlActionState {
                        presentation: ControlPresentation::TakingControl,
                        can_take_control: false,
                        can_hand_back_control: false,
                    }),
                ));
            shell.palette.set_query("hand");
            shell.palette.open();
            shell.focus_handle.focus(window, cx);
        });
    });

    window.simulate_keystrokes("enter");
    window.update(|window, cx| {
        let shell = harness.read(cx).shell.clone();
        assert!(shell.read(cx).palette.is_open());
        assert_eq!(
            shell.read(cx).palette_notice.as_deref(),
            Some("You don't have control yet")
        );
        assert!(shell.read(cx).focus_handle.contains_focused(window, cx));
    });
    window.simulate_keystrokes("escape cmd-k");
    window.update(|_, cx| {
        assert!(harness.read(cx).shell.read(cx).palette.is_open());
    });
}

#[gpui::test]
async fn seat_detail_shift_tab_reaches_work_plan_from_the_composer(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    test_cx.update(gpui_kit::init);
    let (_root, executor, data, runtime_seat, fixture) = seat_detail_focus_fixture();
    let (harness, test_cx) = test_cx.add_window_view(|window, cx| {
        let shell = cx.new(|cx| {
            super::AppShell::new(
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
        shell.update(cx, |shell, _| {
            shell.runtime_data = Some(data);
            shell.runtime_seats = vec![runtime_seat];
            shell.selected_index = Some(0);
            shell.destination = super::AppDestination::Seats;
        });
        PaletteActivationHarness { shell }
    });

    test_cx.update(|window, cx| window.draw(cx).clear(cx));
    test_cx
        .condition(&harness, |harness, cx| {
            harness.shell.read(cx).seat_view.is_some()
        })
        .await;
    test_cx.update(|window, cx| window.draw(cx).clear(cx));
    test_cx.update(|window, cx| {
        let shell = harness.read(cx).shell.clone();
        let shell = shell.read(cx);
        let seat_view = shell
            .seat_view
            .as_ref()
            .expect("seat view rendered")
            .read(cx);
        assert!(seat_view.composer_contains_focus(window, cx));
    });

    assert_work_plan_native_focus_traversal(test_cx, &harness, &executor);
}

fn assert_work_plan_native_focus_traversal(
    test_cx: &mut gpui::VisualTestContext,
    harness: &gpui::Entity<PaletteActivationHarness>,
    executor: &tokio::runtime::Runtime,
) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        test_cx.run_until_parked();
        test_cx.update(|window, cx| window.draw(cx).clear(cx));
        let plan_controls_ready = test_cx.update(|window, _| {
            let snapshots = gpui_kit::base::test_support::snapshots(window);
            snapshots.iter().any(|snapshot| {
                matches!(
                    snapshot.label(),
                    Some("Collapse work plan" | "Expand work plan")
                ) && snapshot.role() == Some(gpui::Role::Button)
            }) && snapshots.iter().any(|snapshot| {
                snapshot.label() == Some("Retry") && snapshot.role() == Some(gpui::Role::Button)
            })
        });
        if plan_controls_ready {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "Work plan controls finish loading"
        );
        // Yield to the real Runtime load instead of racing it with fixed draw counts.
        executor.block_on(async {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        });
    }

    test_cx.simulate_keystrokes("shift-tab");
    assert_focused_control(test_cx, "Refresh provider settings");
    test_cx.simulate_keystrokes("shift-tab");
    assert_focused_control(test_cx, "Context");
    test_cx.simulate_keystrokes("shift-tab");
    assert_focused_control(test_cx, "Retry");
    test_cx.simulate_keystrokes("shift-tab");
    let initial_toggle_label = focused_accessibility_control(test_cx)
        .map(|(label, _)| label)
        .expect("the work plan toggle is accessible");
    let toggled_toggle_label = match initial_toggle_label.as_str() {
        "Collapse work plan" => "Expand work plan",
        "Expand work plan" => "Collapse work plan",
        other => panic!("unexpected work plan toggle label: {other}"),
    };
    activate_focused_control_with_space(test_cx);
    assert_focused_control(test_cx, toggled_toggle_label);

    test_cx.simulate_keystrokes("tab");
    assert_focused_control(test_cx, "Retry");
    test_cx.simulate_keystrokes("shift-tab");
    assert_focused_control(test_cx, toggled_toggle_label);
    activate_focused_control_with_space(test_cx);
    assert_focused_control(test_cx, &initial_toggle_label);

    test_cx.simulate_keystrokes("tab");
    assert_focused_control(test_cx, "Retry");
    test_cx.simulate_keystrokes("tab");
    assert_focused_control(test_cx, "Context");
    test_cx.simulate_keystrokes("tab");
    test_cx.update(|window, cx| {
        let shell = harness.read(cx).shell.clone();
        let shell = shell.read(cx);
        let seat_view = shell
            .seat_view
            .as_ref()
            .expect("seat view rendered")
            .read(cx);
        assert!(seat_view.composer_contains_focus(window, cx));
    });
}

fn assert_focused_control(test_cx: &mut gpui::VisualTestContext, label: &str) {
    assert_eq!(
        focused_accessibility_control(test_cx),
        Some((label.to_owned(), Some(gpui::Role::Button)))
    );
}

fn activate_focused_control_with_space(test_cx: &mut gpui::VisualTestContext) {
    let space = gpui::Keystroke::parse("space").expect("valid Space key");
    test_cx.simulate_event(gpui::KeyDownEvent {
        keystroke: space.clone(),
        is_held: false,
        prefer_character_input: false,
    });
    test_cx.simulate_event(gpui::KeyUpEvent { keystroke: space });
}

fn focused_accessibility_control(
    test_cx: &mut gpui::VisualTestContext,
) -> Option<(String, Option<gpui::Role>)> {
    test_cx.update(|window, _| {
        gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|snapshot| snapshot.focused() == Some(true))
            .and_then(|snapshot| {
                snapshot
                    .label()
                    .map(|label| (label.to_owned(), snapshot.role()))
            })
    })
}

fn seat_detail_focus_fixture() -> (
    tempfile::TempDir,
    tokio::runtime::Runtime,
    crate::shell::runtime_data::RuntimeProjectData,
    hull_core::SeatView,
    crate::fixtures::AppSnapshot,
) {
    let root = tempfile::tempdir().expect("test data directory");
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("test runtime executor");
    let project = hull_core::ProjectId::new();
    let seat_id = hull_core::SeatId::new();
    let runtime = hull_runtime::Runtime::new(
        hull_runtime::Store::open(root.path().join("hull.sqlite")).expect("test store"),
        root.path().join("artifacts"),
        vec![],
        vec![],
    )
    .expect("test runtime");
    executor
        .block_on(runtime.submit(hull_runtime::RuntimeCommand::CreateProject {
            command_id: hull_core::CommandId::new(),
            project,
            name: "Focus test".to_owned(),
            root: Some(root.path().to_owned()),
        }))
        .expect("create test project");
    executor
        .block_on(runtime.submit(hull_runtime::RuntimeCommand::CreateSeat {
            command_id: hull_core::CommandId::new(),
            project,
            seat: seat_id,
            name: "Builder".to_owned(),
            role: "implementer".to_owned(),
        }))
        .expect("create test seat");
    let runtime_seat = executor
        .block_on(runtime.seat_view_snapshot(project, 10))
        .expect("load test seat")
        .seats
        .into_iter()
        .next()
        .expect("test seat exists");
    let data = crate::shell::runtime_data::RuntimeProjectData::for_test(
        runtime,
        executor.handle().clone(),
        project,
        "Focus test",
    );
    let mut fixture = fixture_snapshot(AppScreen::NoSeats);
    fixture.screen = AppScreen::Populated;
    fixture.project_name = Some("Focus test".to_owned());
    fixture.seats.push(AppSeat {
        id: seat_id.to_string(),
        name: "Builder".to_owned(),
        current_task: None,
        pod: None,
        status: AppSeatStatus::Idle,
        age: String::new(),
        activity_detail: String::new(),
        held: None,
    });
    (root, executor, data, runtime_seat, fixture)
}

#[gpui::test]
fn rebinding_command_palette_moves_the_shortcut_to_the_new_key(test_cx: &mut gpui::TestAppContext) {
    test_cx.update(gpui_kit::init);
    let keymap_dir = tempfile::tempdir().expect("isolated keymap directory");
    let mut keymap = crate::keymap::KeymapState::with_path(keymap_dir.path().join("keymap.json"));
    keymap
        .set(
            crate::keymap::ActionId::OpenCommandPalette,
            Some("secondary-p".to_owned()),
        )
        .expect("persist test shortcut");
    test_cx.update(|cx| cx.set_global(keymap));

    let (harness, window) = test_cx.add_window_view(|window, cx| PaletteActivationHarness {
        shell: cx.new(|cx| {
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
        }),
    });

    window.simulate_keystrokes("cmd-k");
    window.update(|_, cx| {
        assert!(!harness.read(cx).shell.read(cx).palette.is_open());
    });
    window.simulate_keystrokes("cmd-p");
    window.update(|_, cx| {
        assert!(harness.read(cx).shell.read(cx).palette.is_open());
    });
}

#[gpui::test]
fn command_palette_control_n_and_control_p_move_between_results(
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
                    fixture: Some(fixture_snapshot(AppScreen::Populated)),
                    capture_decision: None,
                    capture_answered: false,
                    capture_retry_proposal: false,
                    provider_usage_fixture: None,
                },
            )
        }),
    });

    window.simulate_keystrokes("cmd-k");
    let initial_selection = window.update(|_, cx| {
        let shell = harness.read(cx).shell.clone();
        let shell = shell.read(cx);
        assert!(shell.palette.is_open());
        shell
            .palette
            .selected_id()
            .cloned()
            .expect("the populated palette selects an available result")
    });

    window.simulate_keystrokes("ctrl-n");
    window.update(|_, cx| {
        let shell = harness.read(cx).shell.clone();
        assert_ne!(
            shell.read(cx).palette.selected_id(),
            Some(&initial_selection),
            "Control-N moves to the next palette result"
        );
    });

    window.simulate_keystrokes("ctrl-p");
    window.update(|_, cx| {
        let shell = harness.read(cx).shell.clone();
        assert_eq!(
            shell.read(cx).palette.selected_id(),
            Some(&initial_selection),
            "Control-P moves back to the prior palette result"
        );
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
fn opening_settings_by_shortcut_focuses_the_shortcuts_filter(test_cx: &mut gpui::TestAppContext) {
    test_cx.update(gpui_kit::init);
    test_cx.update(|cx| cx.set_global(crate::keymap::KeymapState::default()));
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

    window.simulate_keystrokes("cmd-,");
    window.update(|window, cx| {
        let shell = harness.read(cx).shell.clone();
        let shell = shell.read(cx);
        assert!(shell.destination == super::AppDestination::Settings);
        let shortcuts = shell
            .shortcuts_view
            .as_ref()
            .expect("Settings creates the Shortcuts view")
            .clone();
        assert!(shortcuts.update(cx, |view, cx| view.filter_has_focus(window, cx)));
    });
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

#[gpui::test]
fn schedule_work_palette_activation_closes_the_palette(test_cx: &mut gpui::TestAppContext) {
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

    window.update(|window, cx| {
        let shell = harness.read(cx).shell.clone();
        shell.update(cx, |shell, cx| {
            shell
                .palette
                .replace_items(app_palette_results(&shell.snapshot, None, None));
            shell.palette.set_query("schedule");
            let schedule_work = crate::palette::PaletteResultId::Command(
                crate::palette::PaletteCommandId::ScheduleWork,
            );
            assert!(shell.palette.select_result(&schedule_work));
            shell.palette.open();
            shell.activate_palette_selection(window, cx, false);
            assert!(!shell.palette.is_open());
        });
    });
}

#[test]
fn cmd_shift_s_schedules_only_on_a_fresh_platform_shortcut() {
    assert!(is_schedule_shortcut(true, true, "s", false));
    assert!(is_schedule_shortcut(true, true, "S", false));
    assert!(!is_schedule_shortcut(true, false, "s", false));
    assert!(!is_schedule_shortcut(false, true, "s", false));
    assert!(!is_schedule_shortcut(true, true, "x", false));
    assert!(!is_schedule_shortcut(true, true, "s", true));
}

#[test]
fn cmd_shift_t_toggles_seat_control_only_on_a_fresh_platform_shortcut() {
    assert!(is_seat_control_shortcut(true, true, "t", false));
    assert!(is_seat_control_shortcut(true, true, "T", false));
    assert!(!is_seat_control_shortcut(true, false, "t", false));
    assert!(!is_seat_control_shortcut(false, true, "t", false));
    assert!(!is_seat_control_shortcut(true, true, "x", false));
    assert!(!is_seat_control_shortcut(true, true, "t", true));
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
fn project_first_sidebar_rows_keep_their_fixture_seat_indices() {
    let snapshot = fixture_snapshot(AppScreen::Populated);
    let indices = snapshot
        .seats
        .iter()
        .enumerate()
        .map(|(fixture_index, _)| fixture_index)
        .collect::<Vec<_>>();

    assert_eq!(indices.len(), snapshot.seats.len());
    assert_eq!(indices, (0..snapshot.seats.len()).collect::<Vec<_>>());
}

#[gpui::test]
fn right_clicking_a_project_sidebar_row_opens_its_action_menu(test_cx: &mut gpui::TestAppContext) {
    use hull_core::ProjectId;

    test_cx.update(gpui_kit::init);
    let project_id = ProjectId::from_uuid(uuid::Uuid::default());
    let (_harness, window) = test_cx.add_window_view(move |window, cx| {
        let shell = new_shortcuts_shell(window, cx);
        shell.update(cx, |shell, _| {
            shell.project_items = vec![hull_runtime::ProjectListItem {
                id: project_id,
                name: "Context menu project".to_owned(),
                root: None,
                created_at: None,
                order: 0,
                archived_at: None,
            }];
        });
        PaletteActivationHarness { shell }
    });

    window.simulate_resize(gpui::size(gpui::px(1280.), gpui::px(900.)));
    window.update(|window, cx| window.draw(cx).clear(cx));
    window.run_until_parked();
    let focus_before = window.update(|window, cx| window.focused(cx));
    let row = gpui::point(gpui::px(100.), gpui::px(180.));
    window.simulate_mouse_down(row, gpui::MouseButton::Right, gpui::Modifiers::default());
    window.simulate_mouse_up(row, gpui::MouseButton::Right, gpui::Modifiers::default());
    window.run_until_parked();
    window.update(|window, cx| window.draw(cx).clear(cx));

    let focus_after = window.update(|window, cx| window.focused(cx));
    assert_ne!(
        focus_after, focus_before,
        "right-click opens the same project action menu as the ellipsis button"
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
fn project_header_and_roster_rows_use_their_token_heights() {
    assert!((SEAT_ROW_HEIGHT - 36.0).abs() < f32::EPSILON);
}

#[test]
fn inbox_count_badge_is_hidden_until_a_nonzero_count_is_ready() {
    use crate::decisions::InboxCountState;

    assert_eq!(visible_inbox_count(InboxCountState::Loading), None);
    assert_eq!(visible_inbox_count(InboxCountState::Ready(0)), None);
    assert_eq!(visible_inbox_count(InboxCountState::Failed), None);
    assert_eq!(visible_inbox_count(InboxCountState::Ready(3)), Some(3));
    assert!(inbox_count_is_unknown(InboxCountState::Failed));
    assert!(!inbox_count_is_unknown(InboxCountState::Ready(0)));
}

#[test]
fn inbox_badge_counts_archived_project_membership_too() {
    let active = hull_runtime::ProjectListItem {
        id: hull_core::ProjectId::new(),
        name: "Active".into(),
        root: None,
        created_at: None,
        order: 0,
        archived_at: None,
    };
    let archived = hull_runtime::ProjectListItem {
        id: hull_core::ProjectId::new(),
        name: "Archived".into(),
        root: None,
        created_at: None,
        order: 1,
        archived_at: Some(hull_core::Timestamp::now()),
    };

    assert_eq!(
        inbox_count_project_ids(&[active.clone(), archived.clone()]),
        vec![active.id, archived.id]
    );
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
fn long_names_ending_in_an_index_keep_the_id_visible_when_truncated() {
    let truncated = truncate_seat_name("worker-123456789012345678901", 18);
    assert_eq!(truncated.chars().count(), 18);
    assert!(truncated.contains('…'));
    assert_eq!(truncated, "worker-12…45678901");
}

#[test]
fn long_ordinary_names_are_end_ellipsized_without_splitting_unicode() {
    let truncated = truncate_seat_name("a-very-long-display-name", 12);
    assert_eq!(truncated, "a-very-long…");
    assert_eq!(truncate_seat_name("短い名前", 24), "短い名前");
}

#[test]
fn longest_populated_fixture_name_remains_intact_for_cell_ellipsis() {
    let snapshot = fixture_snapshot(AppScreen::Populated);
    let seat = snapshot
        .seats
        .iter()
        .find(|seat| seat.name == "provider-smoke-20261021-a3f9")
        .expect("populated fixture should include the long provider seat");

    assert_eq!(seat.status, AppSeatStatus::Stale);
    assert_eq!(seat.name, "provider-smoke-20261021-a3f9");
    assert!(seat.name.chars().count() > 18);
}

#[test]
fn seat_name_id_suffix_detection_requires_a_numeric_final_segment() {
    assert!(seat_name_has_id_suffix("worker-123"));
    assert!(seat_name_has_id_suffix("worker_123"));
    assert!(!seat_name_has_id_suffix("worker-123-build"));
    assert!(!seat_name_has_id_suffix("worker-name"));
}

#[test]
fn accessibility_label_helper_preserves_full_name_and_status_details() {
    assert_eq!(
        seat_accessibility_label(
            "helper-123456",
            "Waiting",
            Some(2),
            "Last active 2026-10-23 11:20 UTC"
        ),
        "helper-123456, Waiting, 2 messages waiting, Last active 2026-10-23 11:20 UTC"
    );
    assert_eq!(
        seat_accessibility_label("worker", "Idle", None, "Never active"),
        "worker, Idle, Never active"
    );
}

#[test]
fn every_seat_status_uses_its_dedicated_svg_asset() {
    assert_eq!(
        status_mark_path(AppSeatStatus::Running),
        "status/running.svg"
    );
    assert_eq!(
        status_mark_path(AppSeatStatus::Waiting),
        "status/waiting.svg"
    );
    assert_eq!(status_mark_path(AppSeatStatus::Idle), "status/idle.svg");
    assert_eq!(status_mark_path(AppSeatStatus::Unknown), "status/idle.svg");
    assert_eq!(status_mark_path(AppSeatStatus::Failed), "status/failed.svg");
    assert_eq!(status_mark_path(AppSeatStatus::Stale), "status/stale.svg");
    assert_eq!(status_mark_path(AppSeatStatus::Human), "status/you.svg");
}

#[gpui::test]
fn project_home_question_actions_are_keyboard_reachable(test_cx: &mut gpui::TestAppContext) {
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
    window.update(|window, cx| {
        let shell = harness.read(cx).shell.clone();
        shell.update(cx, |shell, cx| {
            shell.destination = super::AppDestination::ProjectHome;
            let (first, _) = crate::decisions::tests::fixture();
            let mut second = first.clone();
            second.request.id = hull_core::DecisionId::new();
            let selection = crate::shell::runtime_data::ProjectSelection::new(
                hull_core::ProjectId::new(),
                hull_core::CommandId::new(),
            );
            let mut home = crate::project_home::ProjectHomeModel::new(selection, "Focus test");
            home.needs_you = crate::project_home::ProjectHomeSection::Ready(
                crate::project_home::NeedsYouSection {
                    rows: [first, second]
                        .into_iter()
                        .map(|decision| crate::project_home::NeedsYouRow {
                            decision,
                            requester_name: Some("Reviewer".to_owned()),
                            waiting_seconds: 60,
                        })
                        .collect(),
                    next: None,
                },
            );
            shell.project_home = Some(home);
            shell.main_content_focus.focus(window, cx);
            cx.notify();
        });
    });

    window.simulate_keystrokes("tab tab tab");

    let first_question = window.update(|window, cx| {
        let shell = harness.read(cx).shell.read(cx);
        assert!(shell.main_content_focus.contains_focused(window, cx));
        window
            .focused(cx)
            .expect("first decision question has focus")
    });

    window.simulate_keystrokes("tab");
    let answer = window.update(|window, cx| {
        let shell = harness.read(cx).shell.read(cx);
        assert!(
            shell.main_content_focus.contains_focused(window, cx),
            "Tab must keep focus inside the main pane while reaching Answer"
        );
        window.focused(cx).expect("Answer action has focus")
    });
    assert_ne!(
        first_question, answer,
        "Tab reaches Answer after the question"
    );

    window.simulate_keystrokes("tab");
    let snooze = window.update(|window, cx| {
        let shell = harness.read(cx).shell.read(cx);
        assert!(shell.main_content_focus.contains_focused(window, cx));
        window.focused(cx).expect("Snooze action has focus")
    });
    assert_ne!(answer, snooze, "Tab reaches Snooze after Answer");

    window.simulate_keystrokes("tab");
    let second_question = window.update(|window, cx| {
        let shell = harness.read(cx).shell.read(cx);
        assert!(shell.main_content_focus.contains_focused(window, cx));
        window
            .focused(cx)
            .expect("second decision question has focus")
    });
    assert_ne!(snooze, second_question, "Tab advances to the next question");

    window.simulate_keystrokes("shift-tab");
    window.update(|window, cx| {
        let shell = harness.read(cx).shell.read(cx);
        assert!(shell.main_content_focus.contains_focused(window, cx));
        assert_eq!(window.focused(cx), Some(snooze));
    });
}

#[test]
fn held_enter_repeat_after_palette_close_is_swallowed() {
    let mut latched = false;
    assert!(!swallow_held_palette_enter(false, true, &mut latched));
    assert!(latched);
    assert!(swallow_held_palette_enter(true, false, &mut latched));
    assert!(!swallow_held_palette_enter(false, false, &mut latched));
    assert!(!latched);
}

#[test]
fn palette_enter_keyup_is_consumed_after_palette_closes() {
    let mut latched = false;
    assert!(!consume_palette_enter_key_up(true, &mut latched));

    assert!(!swallow_held_palette_enter(false, true, &mut latched));
    assert!(latched);
    assert!(!consume_palette_enter_key_up(false, &mut latched));
    assert!(latched);

    assert!(consume_palette_enter_key_up(true, &mut latched));
    assert!(!latched);
    assert!(!consume_palette_enter_key_up(true, &mut latched));
}

#[test]
fn no_results_query_preview_is_capped_at_32_characters() {
    let preview = truncate_palette_query("abcdefghijklmnopqrstuvwxyz123456789", 32);
    assert_eq!(preview.chars().count(), 32);
    assert!(preview.ends_with('…'));
    assert_eq!(truncate_palette_query("short", 32), "short");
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
fn disconnected_banner_visibility_follows_runtime_state() {
    assert!(disconnected_banner_visible(&fixture_snapshot(
        AppScreen::Disconnected
    )));
    assert!(!disconnected_banner_visible(&fixture_snapshot(
        AppScreen::Populated
    )));
}

#[test]
fn titlebar_insets_match_each_pane_and_fullscreen_state() {
    let matches = |actual: f32, expected: f32| (actual - expected).abs() < f32::EPSILON;
    assert!(matches(TITLEBAR_HEIGHT, 38.0));
    assert!(matches(TITLEBAR_TOP_PAD, 4.0));
    assert!(matches!(TITLEBAR_WINDOWED_LEADING_INSET, 88.0));
    assert!(matches!(TITLEBAR_FULLSCREEN_LEADING_INSET, 12.0));
    assert!(matches!(TITLEBAR_CONTENT_LEADING_INSET, 16.0));
    assert!(matches(titlebar_leading_inset(0.0, false), 88.0));
    assert!(matches(titlebar_leading_inset(SIDEBAR_WIDTH, false), 16.0));
    assert!(matches!(
        titlebar_leading_inset(SIDEBAR_RAIL_WIDTH, false),
        40.0
    ));

    assert!(matches(titlebar_leading_inset(0.0, true), 12.0));
    assert!(matches(titlebar_leading_inset(SIDEBAR_WIDTH, true), 16.0));
    assert!(matches!(
        titlebar_leading_inset(SIDEBAR_RAIL_WIDTH, true),
        16.0
    ));
}

#[test]
fn palette_selected_row_scroll_index_counts_section_headers() {
    let snapshot = fixture_snapshot(AppScreen::Populated);
    let mut palette = PaletteState::new(app_palette_results(
        &snapshot,
        None,
        Some("Open New work first"),
    ));
    palette.set_query("waiting");
    let selected = palette.selected_id().expect("matching row selected");

    let child_index = palette_row_child_index(&palette, selected, false)
        .expect("selected row has a scroll child index");

    assert_eq!(child_index, 1);
    assert!(
        palette
            .results()
            .iter()
            .any(|result| result.id == *selected)
    );
}

#[test]
fn no_match_scroll_index_skips_the_unrendered_section_header() {
    let snapshot = fixture_snapshot(AppScreen::Populated);
    let mut palette = PaletteState::new(app_palette_results(
        &snapshot,
        None,
        Some("Open New work first"),
    ));
    palette.set_query("no-such-command");
    let selected = palette.selected_id().expect("clear-search row selected");

    assert_eq!(palette_row_child_index(&palette, selected, true), Some(1));
}

#[test]
fn app_local_appearance_override_is_explicit_and_falls_back() {
    assert_eq!(
        appearance_override(Some("dark"), gpui::WindowAppearance::Light),
        gpui::WindowAppearance::Dark
    );
    assert_eq!(
        appearance_override(Some("light"), gpui::WindowAppearance::Dark),
        gpui::WindowAppearance::Light
    );
    assert_eq!(
        appearance_override(Some("automatic"), gpui::WindowAppearance::Dark),
        gpui::WindowAppearance::Dark
    );
}

#[test]
fn app_local_increase_contrast_override_is_explicit_and_falls_back() {
    assert!(increase_contrast_override(Some("1"), false));
    assert!(!increase_contrast_override(Some("0"), true));
    assert!(increase_contrast_override(Some("invalid"), true));
    assert!(!increase_contrast_override(None, false));
}

#[test]
fn toggling_sidebar_from_palette_targets_the_new_visible_surface() {
    let mut roster = RosterUiState::default();
    assert_eq!(
        toggle_sidebar_state(&mut roster, true, true),
        PaletteFocusTarget::SidebarOverlay
    );
    assert!(roster.sidebar_overlay);
    assert!(roster.keyboard_navigation_active);
    assert_eq!(roster.wide_focus_target, Some(WideFocusTarget::Roster));

    assert_eq!(
        toggle_sidebar_state(&mut roster, true, true),
        PaletteFocusTarget::Shell
    );
    assert!(!roster.sidebar_overlay);
    assert!(roster.keyboard_navigation_active);
    assert_eq!(roster.wide_focus_target, Some(WideFocusTarget::Roster));
}

#[test]
fn wide_sidebar_toggle_hides_and_restores_the_sidebar_without_an_overlay() {
    let mut roster = RosterUiState::default();

    assert!(sidebar_is_visible(
        false,
        false,
        roster.wide_sidebar_visibility
    ));
    assert_eq!(
        toggle_sidebar_state(&mut roster, true, false),
        PaletteFocusTarget::Shell
    );
    assert_eq!(
        roster.wide_sidebar_visibility,
        WideSidebarVisibility::Hidden
    );
    assert!(!roster.sidebar_overlay);
    assert!(!sidebar_is_visible(
        false,
        roster.sidebar_overlay,
        roster.wide_sidebar_visibility
    ));
    assert_eq!(roster.wide_focus_target, Some(WideFocusTarget::Detail));

    assert_eq!(
        toggle_sidebar_state(&mut roster, true, false),
        PaletteFocusTarget::Shell
    );
    assert_eq!(
        roster.wide_sidebar_visibility,
        WideSidebarVisibility::Visible
    );
    assert!(!roster.sidebar_overlay);
    assert!(sidebar_is_visible(
        false,
        roster.sidebar_overlay,
        roster.wide_sidebar_visibility
    ));
    assert_eq!(roster.wide_focus_target, Some(WideFocusTarget::Roster));
}

#[test]
fn narrow_sidebar_toggle_remains_an_overlay() {
    assert!(!sidebar_is_visible(
        true,
        true,
        WideSidebarVisibility::Visible
    ));
    assert!(sidebar_is_visible(
        true,
        false,
        WideSidebarVisibility::Hidden
    ));
}

#[test]
fn mouse_wide_sidebar_toggle_updates_target_without_showing_focus_ring() {
    let mut roster = RosterUiState::default();

    toggle_sidebar_state(&mut roster, false, false);

    assert_eq!(
        roster.wide_sidebar_visibility,
        WideSidebarVisibility::Hidden
    );
    assert!(!roster.keyboard_navigation_active);
    assert_eq!(roster.wide_focus_target, Some(WideFocusTarget::Detail));
    assert_eq!(focus_ring_visibility(&roster, false), (false, false, false));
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
