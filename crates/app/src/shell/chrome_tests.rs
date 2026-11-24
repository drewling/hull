use super::*;
use crate::{sidebar::PROJECT_PAGE_SIZE, test_wait::RealCondition as _};
use gpui::{Modifiers, MouseButton, MouseDownEvent, MouseUpEvent, point, size};
use hull_runtime::Store as ProjectStore;

fn fixture(window: &mut Window, cx: &mut Context<AppShell>) -> AppShell {
    let launch = crate::launch::AppLaunch {
        data_dir: Some(tempfile::tempdir().unwrap().keep()),
        shell_path: None,
        inherited_shell_environment: Vec::new(),
        fixture: Some(crate::view_model::fixture_snapshot(
            crate::view_model::CaptureState::Populated,
        )),
    };
    AppShell::new(window, cx, launch)
}

fn populated_launch(data_dir: &std::path::Path) -> crate::launch::AppLaunch {
    crate::launch::AppLaunch {
        data_dir: Some(data_dir.to_path_buf()),
        shell_path: None,
        inherited_shell_environment: Vec::new(),
        fixture: Some(crate::view_model::fixture_snapshot(
            crate::view_model::CaptureState::Populated,
        )),
    }
}

async fn focus_visible_label(window: &mut gpui::VisualTestContext, label: &str) -> bool {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        let focused = window.update(|window, cx| {
            window.focus_next(cx);
            window.draw(cx).clear(cx);
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| {
                    item.visible() && item.label() == Some(label) && item.focused() == Some(true)
                })
        });
        if focused {
            return true;
        }
        if std::time::Instant::now() >= deadline {
            return false;
        }
        window.run_until_parked();
        window
            .executor()
            .timer(std::time::Duration::from_millis(16))
            .await;
    }
}

fn click_visible_label(window: &mut gpui::VisualTestContext, label: &str) -> bool {
    let center = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .iter()
            .find(|item| item.visible() && item.label() == Some(label))
            .map(|item| item.bounds().center())
    });
    let Some(center) = center else {
        return false;
    };
    window.simulate_click(center, Modifiers::default());
    window.update(|window, cx| {
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
    });
    true
}

fn press_offscreen_key(window: &mut gpui::VisualTestContext, key: &str) {
    let keystroke = gpui::Keystroke::parse(key).expect("valid synthetic key");
    window.update(|window, cx| {
        let _ = window.dispatch_keystroke(keystroke.clone(), cx);
        let _ = window.dispatch_event(
            gpui::PlatformInput::KeyUp(gpui::KeyUpEvent { keystroke }),
            cx,
        );
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
    });
}

fn open_settings_with_test_host(
    shell: &gpui::Entity<AppShell>,
    window: &mut gpui::VisualTestContext,
    host: &crate::runtime_data::RuntimeHost,
) {
    window.update(|window, cx| {
        shell.update(cx, |shell, cx| {
            assert!(!shell.snapshot.seats.is_empty());
            shell.ui.roster.wide_focus_target = Some(WideFocusTarget::Roster);
            shell.open_settings(window, cx);
            let settings = shell.settings_view.clone().expect("Settings view");
            settings.update(cx, |view, cx| {
                view.set_runtime_state(Some(host.data()), false, cx);
            });
        });
    });
}

fn full_shell_window(
    test_cx: &mut gpui::TestAppContext,
) -> (
    tempfile::TempDir,
    gpui::Entity<AppShell>,
    gpui::VisualTestContext,
) {
    test_cx.executor().allow_parking();
    test_cx.update(|cx| {
        crate::theme::init_test_app(cx);
        cx.set_global(KeymapState::default());
    });
    let app_root = tempfile::tempdir().expect("scratch app data");
    let launch = populated_launch(app_root.path());
    let (window_handle, shell) = test_cx
        .update(|cx| {
            gpui_kit::open_window(gpui::WindowOptions::default(), cx, move |window, cx| {
                cx.new(|cx| AppShell::new(window, cx, launch))
            })
        })
        .expect("full Shell window opens");
    let window = gpui::VisualTestContext::from_window(window_handle, test_cx);
    window.simulate_resize(size(px(1280.), px(800.)));
    (app_root, shell, window)
}

fn full_shell_with_test_host(
    test_cx: &mut gpui::TestAppContext,
) -> (
    tempfile::TempDir,
    tempfile::TempDir,
    crate::runtime_data::RuntimeHost,
    gpui::Entity<AppShell>,
    gpui::VisualTestContext,
) {
    let (app_root, shell, mut window) = full_shell_window(test_cx);
    let host_root = tempfile::tempdir().expect("scratch provider host data");
    let host = crate::runtime_data::test_support::start_test_host(host_root.path().to_owned())
        .expect("scratch provider host starts");
    open_settings_with_test_host(&shell, &mut window, &host);
    (app_root, host_root, host, shell, window)
}

fn dialog_state(
    shell: &gpui::Entity<AppShell>,
    window: &mut gpui::VisualTestContext,
) -> (AppDestination, bool, Vec<String>) {
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let destination = shell.read(cx).destination;
        let open = gpui_component::WindowExt::has_active_dialog(window, cx);
        let labels = gpui_kit::base::test_support::snapshots(window)
            .iter()
            .filter_map(|item| item.label().map(str::to_owned))
            .collect();
        (destination, open, labels)
    })
}

#[gpui::test]
fn preserved_data_notice_stays_until_keyboard_dismissed(test_cx: &mut gpui::TestAppContext) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let (shell, window) = test_cx.add_window_view(fixture);
    window.simulate_resize(size(px(1280.), px(800.)));
    window.update(|window, cx| {
        shell.update(cx, |shell, cx| {
            shell.data_reset_notice = Some("Previous Hull data is preserved as backup.".to_owned());
            shell.set_destination(AppDestination::ProjectHome, cx);
        });
        window.draw(cx).clear(cx);
    });
    for _ in 0..32 {
        window.simulate_keystrokes("tab");
        let focused = window.update(|window, cx| {
            window.draw(cx).clear(cx);
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item.label() == Some("Dismiss") && item.focused() == Some(true))
        });
        if focused {
            break;
        }
    }
    window.update(|window, cx| {
        assert!(shell.read(cx).data_reset_notice.is_some());
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item.label() == Some("Dismiss") && item.focused() == Some(true))
        );
    });
    window.simulate_keystrokes("space");
    window.update(|_, cx| assert!(shell.read(cx).data_reset_notice.is_none()));
}

#[gpui::test]
async fn lead_chat_shortcut_works_after_clicking_a_project(test_cx: &mut gpui::TestAppContext) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    test_cx.update(|cx| cx.set_global(KeymapState::default()));
    let root = tempfile::tempdir().unwrap();
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let (runtime, data, seat) = seat_fixture(root.path(), &executor);
    let provision = executor
        .block_on(runtime.ensure_default_project_lead(seat.project))
        .unwrap();
    executor
        .block_on(runtime.transfer_project_lead(
            seat.project,
            provision.designation.seat.unwrap(),
            seat.seat,
        ))
        .unwrap();
    let target = SeatViewTarget {
        project: Some(seat.project),
        seat: seat.seat,
    };
    let (shell, window) = test_cx.add_window_view(fixture);
    window.simulate_resize(size(px(1280.), px(800.)));
    window.update(|window, cx| {
        shell.update(cx, |shell, cx| {
            mount_seat_project(shell, data, seat, window, cx);
            shell.project_home.as_mut().unwrap().lead_designation =
                crate::project_home::ProjectHomeSection::Ready(hull_core::ProjectLeadDesignation {
                    state: hull_core::ProjectLeadState::Designated,
                    seat: Some(target.seat),
                });
        });
        window.draw(cx).clear(cx);
    });
    let project = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .iter()
            .find(|item| item.label() == Some("Project Project"))
            .expect("project row")
            .bounds()
    });
    window.simulate_click(project.center(), Modifiers::default());
    window.update(|window, cx| {
        assert!(
            shell.read(cx).focus_handle.contains_focused(window, cx),
            "project click must leave keyboard focus inside the shell"
        );
        window.draw(cx).clear(cx);
    });
    window.simulate_keystrokes("cmd-n");
    window
        .condition(&shell, |shell, _| shell.seat_view_target == Some(target))
        .await;
}

#[gpui::test]
fn revoked_lead_disables_message_action_without_a_restore_prompt(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    test_cx.update(|cx| cx.set_global(KeymapState::default()));
    let root = tempfile::tempdir().unwrap();
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let (_runtime, data, seat) = seat_fixture(root.path(), &executor);
    let (shell, window) = test_cx.add_window_view(fixture);
    window.update(|window, cx| {
        shell.update(cx, |shell, cx| {
            mount_seat_project(shell, data, seat, window, cx);
            shell.project_home.as_mut().unwrap().lead_designation =
                crate::project_home::ProjectHomeSection::Ready(hull_core::ProjectLeadDesignation {
                    state: hull_core::ProjectLeadState::Revoked,
                    seat: None,
                });
            shell.set_destination(AppDestination::ProjectHome, cx);
            shell.focus_handle.focus(window, cx);
        });
        window.draw(cx).clear(cx);
    });
    let target_before = window.update(|_, cx| shell.read(cx).seat_view_target);
    window.update(|window, _| {
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        assert!(
            snapshots
                .iter()
                .any(|item| item.label() == Some("This project has no lead."))
        );
        let message_lead = snapshots
            .iter()
            .find(|item| item.label() == Some("Message lead"))
            .expect("Message lead action remains visible");
        assert_eq!(message_lead.disabled(), Some(true));
        assert!(
            !snapshots
                .iter()
                .any(|item| item.label() == Some("Restore default lead"))
        );
    });
    window.simulate_keystrokes("cmd-n");
    window.update(|_, cx| {
        let shell = shell.read(cx);
        assert!(shell.new_work_notice.is_none());
        assert_eq!(shell.destination, AppDestination::ProjectHome);
        assert_eq!(shell.seat_view_target, target_before);
    });
}

#[gpui::test]
fn failed_lead_status_keeps_message_action_available_and_offers_retry(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    test_cx.update(|cx| cx.set_global(KeymapState::default()));
    let root = tempfile::tempdir().unwrap();
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let (_runtime, data, seat) = seat_fixture(root.path(), &executor);
    let (shell, window) = test_cx.add_window_view(fixture);
    window.update(|window, cx| {
        shell.update(cx, |shell, cx| {
            mount_seat_project(shell, data, seat, window, cx);
            shell.project_home.as_mut().unwrap().lead_designation =
                crate::project_home::ProjectHomeSection::Failed(
                    crate::runtime_data::ProjectLoadError::Busy,
                );
            shell.set_destination(AppDestination::ProjectHome, cx);
            shell.focus_handle.focus(window, cx);
        });
        window.draw(cx).clear(cx);
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        assert!(
            !snapshots
                .iter()
                .any(|item| { item.label() == Some("This project has no lead.") })
        );
        assert!(
            snapshots
                .iter()
                .any(|item| { item.label() == Some("Default lead status unavailable") })
        );
        assert!(snapshots.iter().any(|item| item.label() == Some("Retry")));
        assert!(
            snapshots
                .iter()
                .find(|item| item.label() == Some("Message lead"))
                .is_some_and(|item| item.disabled() != Some(true))
        );
    });
}

#[gpui::test]
async fn lead_chat_shortcut_initializes_an_uninitialized_lead(test_cx: &mut gpui::TestAppContext) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    test_cx.update(|cx| cx.set_global(KeymapState::default()));
    let root = tempfile::tempdir().unwrap();
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let (runtime, data, seat) = seat_fixture(root.path(), &executor);
    let project = seat.project;
    let (shell, window) = test_cx.add_window_view(fixture);
    window.update(|window, cx| {
        shell.update(cx, |shell, cx| {
            mount_seat_project(shell, data, seat, window, cx);
            shell.project_home.as_mut().unwrap().lead_designation =
                crate::project_home::ProjectHomeSection::Ready(hull_core::ProjectLeadDesignation {
                    state: hull_core::ProjectLeadState::Uninitialized,
                    seat: None,
                });
            // Capture fixtures suppress project loads; exercise the live navigation path.
            shell.capture_mode = false;
            shell.set_destination(AppDestination::ProjectHome, cx);
            shell.focus_handle.focus(window, cx);
        });
        window.draw(cx).clear(cx);
    });
    window.simulate_keystrokes("cmd-n");
    window.update(|_, cx| {
        assert_eq!(
            shell.read(cx).new_work_notice.as_deref(),
            Some("The project lead is starting. Try again after the project loads.")
        )
    });
    window
        .condition(&shell, |shell, _| {
            !shell.load_in_flight && !shell.load_pending && shell.capacity_wait_task.is_none()
        })
        .await;
    let designation = executor
        .block_on(runtime.project_lead_designation(project))
        .unwrap();
    assert_eq!(designation.state, hull_core::ProjectLeadState::Designated);
    assert!(designation.seat.is_some());
}

#[test]
fn sidebar_width_clamps_to_bounds_and_leaves_content_room() {
    assert_eq!(super::chrome::clamped_sidebar_width(100., 1280.), 220.);
    assert_eq!(super::chrome::clamped_sidebar_width(500., 1280.), 360.);
    assert_eq!(super::chrome::clamped_sidebar_width(500., 760.), 280.);
}

#[gpui::test]
fn sidebar_toggle_preserves_keyboard_focus_and_button_restores_its_focus(
    cx: &mut gpui::TestAppContext,
) {
    cx.update(|cx| {
        crate::theme::init_test_app(cx);
        cx.set_global(KeymapState::default());
    });
    let (shell, window) = cx.add_window_view(fixture);
    window.simulate_resize(size(px(1280.), px(800.)));
    window.update(|window, cx| {
        let focus = shell.read(cx).main_content_focus.clone();
        focus.focus(window, cx);
        window.draw(cx).clear(cx);
    });
    window.simulate_keystrokes("cmd-\\");
    window.update(|window, cx| {
        assert_eq!(
            shell.read(cx).ui.roster.wide_sidebar_visibility,
            WideSidebarVisibility::Hidden
        );
        assert!(shell.read(cx).main_content_focus.is_focused(window));
        window.draw(cx).clear(cx);
    });
    assert!(window.debug_bounds("rail-hull-conversation").is_some());
    window.simulate_resize(size(px(960.), px(800.)));
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
    });
    assert!(window.debug_bounds("rail-hull-conversation").is_some());
    let toggle = window.debug_bounds("sidebar-toggle").unwrap();
    window.simulate_click(toggle.center(), Modifiers::default());
    window.update(|window, cx| {
        assert_eq!(
            shell.read(cx).ui.roster.wide_sidebar_visibility,
            WideSidebarVisibility::Visible
        );
        assert!(shell.read(cx).sidebar_toggle_focus.is_focused(window));
    });
    window.simulate_keystrokes("cmd-\\");
    window.update(|window, cx| {
        let shell = shell.read(cx);
        assert_eq!(
            shell.ui.roster.wide_sidebar_visibility,
            WideSidebarVisibility::Hidden
        );
        assert!(shell.sidebar_toggle_focus.is_focused(window));
        assert!(
            !shell.ui.roster.keyboard_navigation_active,
            "toggle must not paint a roster focus ring"
        );
    });
    window.simulate_keystrokes("space");
    window.update(|window, cx| {
        let shell = shell.read(cx);
        assert_eq!(
            shell.ui.roster.wide_sidebar_visibility,
            WideSidebarVisibility::Visible
        );
        assert!(shell.sidebar_toggle_focus.is_focused(window));
    });
}

fn seat_fixture(
    root: &std::path::Path,
    executor: &tokio::runtime::Runtime,
) -> (
    hull_runtime::Runtime,
    crate::runtime_data::RuntimeProjectData,
    hull_core::SeatView,
) {
    let store = ProjectStore::open(root.join("hull.sqlite")).unwrap();
    let runtime =
        hull_runtime::Runtime::new(store, root.join("artifacts"), vec![], vec![]).unwrap();
    let project = hull_core::ProjectId::new();
    let seat = hull_core::SeatId::new();
    executor
        .block_on(runtime.create_project(project, "Project".into(), root.to_path_buf()))
        .unwrap();
    executor
        .block_on(runtime.create_seat(project, seat, "Lead".into(), "lead".into()))
        .unwrap();
    let snapshot = executor
        .block_on(runtime.seat_view_snapshot(project, 20))
        .unwrap();
    let view = snapshot
        .seats
        .into_iter()
        .find(|view| view.seat == seat)
        .unwrap();
    let data = crate::runtime_data::RuntimeProjectData::for_test_with_data_dir(
        runtime.clone(),
        executor.handle().clone(),
        project,
        "Project",
        root.to_path_buf(),
    );
    (runtime, data, view)
}

fn mount_seat_project(
    shell: &mut AppShell,
    data: crate::runtime_data::RuntimeProjectData,
    view: hull_core::SeatView,
    window: &mut Window,
    cx: &mut Context<AppShell>,
) {
    let project = view.project;
    let project_item = hull_core::ProjectListItem {
        id: project,
        name: "Project".into(),
        root: std::env::temp_dir(),
        created_at: hull_core::Timestamp::now(),
        order: 0,
        archived_at: None,
    };
    let sidebar = cx.new(|_| Sidebar::new(vec![project_item]));
    cx.subscribe_in(&sidebar, window, AppShell::on_sidebar_event)
        .detach();
    shell.sidebar = sidebar;
    shell.snapshot.project_name = Some("Project".into());
    shell.snapshot.availability = crate::view_model::RosterAvailability::Available;
    shell.snapshot.seats = vec![view.clone()];
    shell.runtime_data = Some(data);
    let mut home = crate::project_home::ProjectHomeModel::new(
        crate::runtime_data::ProjectSelection::new(project, hull_core::CommandId::new()),
        "Project",
    );
    home.seats = crate::project_home::ProjectHomeSection::Ready(vec![
        crate::project_home::ProjectHomeSeat {
            view,
            role: Some("lead".into()),
            pod: None,
        },
    ]);
    shell.project_home = Some(home);
    shell.sync_sidebar(cx);
    cx.notify();
}

#[gpui::test]
fn lead_chat_shortcut_works_with_project_row_focused(cx: &mut gpui::TestAppContext) {
    cx.executor().allow_parking();
    cx.update(crate::theme::init_test_app);
    cx.update(|cx| cx.set_global(KeymapState::default()));
    let root = tempfile::tempdir().unwrap();
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let (_runtime, data, seat) = seat_fixture(root.path(), &executor);
    let target = SeatViewTarget {
        project: Some(seat.project),
        seat: seat.seat,
    };
    let (shell, window) = cx.add_window_view(fixture);
    window.simulate_resize(size(px(1280.), px(800.)));
    window.update(|window, cx| {
        shell.update(cx, |shell, cx| {
            mount_seat_project(shell, data, seat, window, cx);
            shell.project_home.as_mut().unwrap().lead_designation =
                crate::project_home::ProjectHomeSection::Ready(hull_core::ProjectLeadDesignation {
                    state: hull_core::ProjectLeadState::Designated,
                    seat: Some(target.seat),
                });
        });
        window.draw(cx).clear(cx);
    });
    let mut found = false;
    for _ in 0..40 {
        found = window.update(|window, cx| {
            window.focus_next(cx);
            window.draw(cx).clear(cx);
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item.label() == Some("Project Project") && item.focused() == Some(true))
        });
        if found {
            break;
        }
    }
    assert!(found, "project row owns keyboard focus");
    window.simulate_keystrokes("cmd-n");
    window.update(|_, cx| assert_eq!(shell.read(cx).seat_view_target, Some(target)));
}

fn focus_sidebar_descendant(window: &mut gpui::VisualTestContext, shell: &gpui::Entity<AppShell>) {
    for _ in 0..24 {
        let found = window.update(|window, cx| {
            window.focus_next(cx);
            window.draw(cx).clear(cx);
            shell
                .read(cx)
                .sidebar_region_focus
                .contains_focused(window, cx)
        });
        if found {
            break;
        }
    }
    window.update(|window, cx| {
        assert!(
            shell
                .read(cx)
                .sidebar_region_focus
                .contains_focused(window, cx),
            "sidebar descendant owns focus"
        )
    });
}

#[gpui::test]
fn keyboard_collapse_from_sidebar_row_moves_focus_to_rail_not_composer(
    cx: &mut gpui::TestAppContext,
) {
    cx.executor().allow_parking();
    cx.update(|cx| {
        crate::theme::init_test_app(cx);
        cx.set_global(KeymapState::default());
    });
    let root = tempfile::tempdir().unwrap();
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let (runtime, data, seat) = seat_fixture(root.path(), &executor);
    let (shell, window) = cx.add_window_view(fixture);
    window.simulate_resize(size(px(1280.), px(800.)));
    window.update(|window, cx| {
        shell.update(cx, |shell, cx| {
            mount_seat_project(shell, data, seat, window, cx)
        });
        window.draw(cx).clear(cx);
    });
    let row = window
        .debug_bounds("sidebar-seat-label")
        .expect("real seat row");
    window.simulate_click(row.center(), Modifiers::default());
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
    });
    let view = window.update(|_, cx| shell.read(cx).seat_view.clone().expect("seat opened"));
    focus_sidebar_descendant(window, &shell);
    window.simulate_keystrokes("cmd-\\");
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        let shell = shell.read(cx);
        assert!(shell.overlay_focus_handle.is_focused(window));
        assert!(!view.read(cx).composer_contains_focus(window, cx));
    });
    executor
        .block_on(runtime.shutdown(hull_runtime::ShutdownMode::Drain))
        .unwrap();
}

#[gpui::test]
fn enter_on_sidebar_toggle_does_not_open_a_roster_seat(cx: &mut gpui::TestAppContext) {
    let (_app_root, shell, mut window) = full_shell_window(cx);
    window.update(|window, cx| {
        shell.update(cx, |shell, cx| {
            shell.destination = AppDestination::Seats;
            shell.selected_index = None;
            shell.ui.roster.keyboard_navigation_active = true;
            shell.ui.roster.wide_focus_target = Some(WideFocusTarget::Roster);
            shell.sidebar_toggle_focus.focus(window, cx);
            cx.notify();
        });
        window.draw(cx).clear(cx);
    });
    window.simulate_keystrokes("enter");
    window.update(|window, cx| {
        let shell = shell.read(cx);
        assert_eq!(
            shell.ui.roster.wide_sidebar_visibility,
            WideSidebarVisibility::Hidden
        );
        assert!(
            shell.selected_index.is_none(),
            "Enter on toggle must not select a seat"
        );
        assert!(shell.sidebar_toggle_focus.is_focused(window));
    });
}

#[gpui::test]
async fn enter_activates_provider_choice_in_full_shell(test_cx: &mut gpui::TestAppContext) {
    let (_app_root, _host_root, mut host, shell, mut window) = full_shell_with_test_host(test_cx);
    assert!(focus_visible_label(&mut window, "Add provider").await);

    press_offscreen_key(&mut window, "enter");
    let (destination, open, labels) = dialog_state(&shell, &mut window);
    assert_eq!(destination, AppDestination::Settings);
    assert!(open, "Enter on Add provider opens its chooser");
    assert!(labels.iter().any(|label| label == "Cancel"));
    assert!(
        focus_visible_label(
            &mut window,
            "OpenAI-compatible. Local servers and compatible APIs"
        )
        .await
    );

    press_offscreen_key(&mut window, "enter");
    let (destination, open, labels) = dialog_state(&shell, &mut window);
    assert_eq!(destination, AppDestination::Settings);
    assert!(
        open,
        "Enter activates the focused choice without confirming the dialog"
    );
    assert!(labels.iter().any(|label| label == "Server URL"));
    assert!(labels.iter().any(|label| label == "Back to providers"));
    assert!(click_visible_label(&mut window, "Back to providers"));
    assert!(
        focus_visible_label(
            &mut window,
            "OpenAI-compatible. Local servers and compatible APIs"
        )
        .await
    );
    press_offscreen_key(&mut window, "escape");
    let (destination, open, _) = dialog_state(&shell, &mut window);
    assert_eq!(destination, AppDestination::Settings);
    assert!(!open, "Escape closes the provider chooser");
    crate::runtime_data::test_support::shutdown_test_host(&mut host);
}

#[gpui::test]
fn enter_still_selects_roster_outside_settings(test_cx: &mut gpui::TestAppContext) {
    let (_app_root, shell, mut window) = full_shell_window(test_cx);
    window.update(|window, cx| {
        shell.update(cx, |shell, _cx| {
            assert!(!shell.snapshot.seats.is_empty());
            shell.destination = AppDestination::ProjectHome;
            shell.selected_index = None;
            shell.rail_index = 0;
            shell.ui.roster.wide_focus_target = Some(WideFocusTarget::Roster);
        });
        window.draw(cx).clear(cx);
    });
    window.simulate_keystrokes("enter");
    window.update(|_, cx| {
        let shell = shell.read(cx);
        assert_eq!(shell.destination, AppDestination::Seats);
        assert_eq!(shell.selected_index, Some(0));
    });
}

#[gpui::test]
fn sidebar_toggle_exposes_accessible_name_and_shortcut_tooltip(cx: &mut gpui::TestAppContext) {
    cx.update(|cx| {
        crate::theme::init_test_app(cx);
        cx.set_global(KeymapState::default());
    });
    let (shell, window) = cx.add_window_view(fixture);
    window.simulate_resize(size(px(1280.), px(800.)));
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        assert!(
            snapshots
                .iter()
                .any(|snapshot| snapshot.label() == Some("Collapse sidebar (⌘\\)"))
        );
        assert_eq!(
            super::chrome::sidebar_toggle_tooltip(
                "Collapse sidebar",
                cx.try_global::<KeymapState>()
            ),
            "Collapse sidebar (⌘\\)"
        );
    });
    let toggle = window.debug_bounds("sidebar-toggle").unwrap();
    window.simulate_click(toggle.center(), Modifiers::default());
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|snapshot| snapshot.label() == Some("Expand sidebar (⌘\\)"))
        );
        assert_eq!(
            super::chrome::sidebar_toggle_tooltip("Expand sidebar", cx.try_global::<KeymapState>()),
            "Expand sidebar (⌘\\)"
        );
        assert!(shell.read(cx).sidebar_toggle_focus.is_focused(window));
    });
}

#[gpui::test]
fn shortcut_moves_sidebar_focus_to_the_collapsed_rail(cx: &mut gpui::TestAppContext) {
    cx.update(|cx| {
        crate::theme::init_test_app(cx);
        cx.set_global(KeymapState::default());
    });
    let (shell, window) = cx.add_window_view(fixture);
    window.simulate_resize(size(px(1280.), px(800.)));
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
    });
    focus_sidebar_descendant(window, &shell);
    window.simulate_keystrokes("cmd-\\");
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        let shell = shell.read(cx);
        assert_eq!(
            shell.ui.roster.wide_sidebar_visibility,
            WideSidebarVisibility::Hidden
        );
        assert!(shell.overlay_focus_handle.is_focused(window));
    });
}

#[gpui::test]
fn shortcut_keeps_focus_on_the_project_switcher(cx: &mut gpui::TestAppContext) {
    cx.update(|cx| {
        crate::theme::init_test_app(cx);
        cx.set_global(KeymapState::default());
    });
    let (shell, window) = cx.add_window_view(fixture);
    window.simulate_resize(size(px(1280.), px(800.)));
    let switcher = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|snapshot| {
                snapshot
                    .label()
                    .is_some_and(|label| label.starts_with("Project switcher"))
            })
            .expect("project switcher")
            .bounds()
    });
    window.simulate_click(switcher.center(), Modifiers::default());
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
    });
    window.update(|window, cx| {
        assert!(
            shell
                .read(cx)
                .sidebar_switcher_focus
                .contains_focused(window, cx)
        )
    });
    window.simulate_keystrokes("cmd-\\");
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        let shell = shell.read(cx);
        assert_eq!(
            shell.ui.roster.wide_sidebar_visibility,
            WideSidebarVisibility::Hidden
        );
        assert!(shell.sidebar_switcher_focus.contains_focused(window, cx));
    });
}

fn project_switcher_bounds(
    window: &mut gpui::VisualTestContext,
) -> Vec<gpui::Bounds<gpui::Pixels>> {
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .iter()
            .filter(|snapshot| {
                snapshot
                    .label()
                    .is_some_and(|label| label.starts_with("Project switcher"))
            })
            .map(|snapshot| snapshot.bounds())
            .collect()
    })
}

#[gpui::test]
fn project_switcher_menu_fits_at_minimum_window_width_in_light_and_dark(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.update(crate::theme::init_test_app);
    test_cx.update(|cx| {
        cx.bind_keys(crate::sidebar::switcher_bindings());
        cx.set_global(KeymapState::default());
    });
    let (shell, window) = test_cx.add_window_view(fixture);
    window.simulate_resize(size(px(crate::MAIN_WINDOW_MIN_WIDTH), px(800.)));

    let open_menu = |window: &mut gpui::VisualTestContext| {
        let switcher = project_switcher_bounds(window)[0];
        window.simulate_click(switcher.center(), Modifiers::default());
        let window_width = window.update(|window, cx| {
            window.draw(cx).clear(cx);
            window.simulate_next_frame(cx);
            window.draw(cx).clear(cx);
            window.bounds().size.width
        });
        let menu_bounds = window
            .debug_bounds("project-switcher-menu")
            .expect("project switcher menu bounds");
        (menu_bounds, window_width)
    };
    let assert_fits = |bounds: gpui::Bounds<gpui::Pixels>, window_width: gpui::Pixels| {
        assert_eq!(bounds.size.width, px(240.));
        assert!(bounds.origin.x >= px(0.));
        assert!(bounds.origin.x + bounds.size.width <= window_width);
    };

    let (light_bounds, light_window_width) = open_menu(window);
    assert_fits(light_bounds, light_window_width);
    window.simulate_keystrokes("escape");
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert!(
            shell
                .read(cx)
                .sidebar_switcher_focus
                .contains_focused(window, cx)
        );
    });

    window.update(|_, cx| {
        shell.update(cx, |shell, cx| {
            shell.set_appearance_override(Some(gpui::WindowAppearance::Dark), cx);
            cx.notify();
        });
    });
    let (dark_bounds, dark_window_width) = open_menu(window);
    assert_fits(dark_bounds, dark_window_width);
}

#[gpui::test]
fn project_switcher_escape_closes_appearance_before_parent(cx: &mut gpui::TestAppContext) {
    cx.update(|cx| {
        crate::theme::init_test_app(cx);
        cx.bind_keys(crate::sidebar::switcher_bindings());
        cx.set_global(KeymapState::default());
    });
    let (shell, window) = cx.add_window_view(fixture);
    window.simulate_resize(size(px(crate::MAIN_WINDOW_MIN_WIDTH), px(800.)));
    let switcher = project_switcher_bounds(window)[0];
    window.simulate_click(switcher.center(), Modifiers::default());
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
    });
    window.simulate_keystrokes("down down right");
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
    });
    let visible = |window: &mut gpui::VisualTestContext, label: &str| {
        window.update(|window, cx| {
            window.draw(cx).clear(cx);
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item.label() == Some(label))
        })
    };
    assert!(visible(window, "System"));
    let submenu = window
        .debug_bounds("project-appearance-menu")
        .expect("appearance submenu bounds");
    let window_width = window.update(|window, _| window.bounds().size.width);
    assert!(submenu.origin.x >= px(0.));
    assert!(submenu.origin.x + submenu.size.width <= window_width);
    window.simulate_keystrokes("escape");
    assert!(!visible(window, "System"));
    assert!(visible(window, "Appearance"));
    window.simulate_keystrokes("escape");
    assert!(!visible(window, "Appearance"));
    window.update(|window, cx| {
        assert!(
            shell
                .read(cx)
                .sidebar_switcher_focus
                .contains_focused(window, cx)
        );
    });
    window.simulate_keystrokes("space");
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
    });
    assert!(visible(window, "Appearance"));
    window.simulate_keystrokes("down down right down down enter");
    window.update(|_, cx| {
        assert_eq!(
            shell.read(cx).ui.appearance_override,
            Some(WindowAppearance::Dark)
        );
    });
}

#[gpui::test]
fn project_switcher_pointer_selects_appearance_and_dismisses_outside(
    cx: &mut gpui::TestAppContext,
) {
    cx.update(|cx| {
        crate::theme::init_test_app(cx);
        cx.set_global(KeymapState::default());
    });
    let (shell, window) = cx.add_window_view(fixture);
    window.simulate_resize(size(px(1280.), px(800.)));
    let switcher = project_switcher_bounds(window)[0];
    window.simulate_click(switcher.center(), Modifiers::default());
    click_switcher_item(window, "Appearance");
    let dark = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .iter()
            .find(|item| {
                item.label() == Some("Dark") && item.role() == Some(gpui::Role::MenuItemCheckBox)
            })
            .expect("dark appearance")
            .bounds()
    });
    window.simulate_click(dark.center(), Modifiers::default());
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert_eq!(
            shell.read(cx).ui.appearance_override,
            Some(WindowAppearance::Dark)
        );
        assert!(
            !gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item.label() == Some("Appearance"))
        );
    });
    window.simulate_click(switcher.center(), Modifiers::default());
    click_switcher_item(window, "Appearance");
    window.simulate_click(point(px(1100.), px(700.)), Modifiers::default());
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        assert!(
            !snapshots
                .iter()
                .any(|item| item.label() == Some("Appearance"))
        );
        assert!(!snapshots.iter().any(|item| item.label() == Some("Dark")));
    });
    window.simulate_click(switcher.center(), Modifiers::default());
    click_switcher_item(window, "Appearance");
    click_switcher_item(window, "Add project…");
    assert!(window.did_prompt_for_paths());
    window.simulate_path_prompt_response(|_| None);
}

#[gpui::test]
async fn project_switcher_loads_more_without_closing(cx: &mut gpui::TestAppContext) {
    cx.executor().allow_parking();
    cx.update(|cx| {
        crate::theme::init_test_app(cx);
        cx.set_global(KeymapState::default());
    });
    let root = tempfile::tempdir().unwrap();
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let (runtime, data, seat) = switcher_projects_fixture(root.path(), &executor);
    let host = data.host_data();
    let (shell, window) = cx.add_window_view(fixture);
    window.simulate_resize(size(px(1280.), px(800.)));
    let sidebar = window.update(|window, cx| {
        shell.update(cx, |shell, cx| {
            mount_seat_project(shell, data, seat, window, cx)
        });
        let sidebar = shell.read(cx).sidebar.clone();
        sidebar.update(cx, |sidebar, cx| sidebar.reload(host, cx));
        sidebar
    });
    window
        .condition(&sidebar, |sidebar, _| {
            sidebar.projects().len() == PROJECT_PAGE_SIZE
        })
        .await;
    let switcher = project_switcher_bounds(window)[0];
    window.simulate_click(switcher.center(), Modifiers::default());
    scroll_switcher_to_bottom(window);
    click_switcher_item(window, "Load more projects");
    window
        .condition(&sidebar, |sidebar, _| {
            sidebar.projects().len() == PROJECT_PAGE_SIZE + 1
        })
        .await;
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        assert!(
            snapshots
                .iter()
                .any(|item| item.label() == Some("Appearance"))
        );
        assert!(
            snapshots
                .iter()
                .any(|item| item.label() == Some("Beta project"))
        );
    });
    executor
        .block_on(runtime.shutdown(hull_runtime::ShutdownMode::Drain))
        .unwrap();
}

#[gpui::test]
async fn project_switcher_retries_failed_page_and_refresh_without_losing_rows(
    cx: &mut gpui::TestAppContext,
) {
    cx.executor().allow_parking();
    cx.update(|cx| {
        crate::theme::init_test_app(cx);
        cx.set_global(KeymapState::default());
    });
    let root = tempfile::tempdir().unwrap();
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let (runtime, data, seat) = switcher_projects_fixture(root.path(), &executor);
    let host = data.host_data();
    let (shell, window) = cx.add_window_view(fixture);
    window.simulate_resize(size(px(1280.), px(800.)));
    let failures = std::rc::Rc::new(std::cell::Cell::new(0));
    let sidebar = window.update(|window, cx| {
        shell.update(cx, |shell, cx| {
            mount_seat_project(shell, data, seat, window, cx);
            let count = failures.clone();
            cx.subscribe_in(&shell.sidebar, window, move |_, _, event, _, _| {
                if matches!(event, crate::sidebar::SidebarEvent::ProjectListFailed) {
                    count.set(count.get() + 1);
                }
            })
            .detach();
        });
        let sidebar = shell.read(cx).sidebar.clone();
        sidebar.update(cx, |sidebar, cx| sidebar.reload(host.clone(), cx));
        sidebar
    });
    window
        .real_condition(&sidebar, "project switcher initial page", |sidebar, _| {
            sidebar.projects().len() == PROJECT_PAGE_SIZE
        })
        .await;
    let switcher = project_switcher_bounds(window)[0];
    window.simulate_click(switcher.center(), Modifiers::default());
    scroll_switcher_to_bottom(window);
    executor
        .block_on(runtime.shutdown(hull_runtime::ShutdownMode::Drain))
        .unwrap();
    assert!(
        executor
            .block_on(runtime.list_projects(PROJECT_PAGE_SIZE, PROJECT_PAGE_SIZE))
            .is_err()
    );
    let before = failures.get();
    scroll_switcher_to_bottom(window);
    click_switcher_item(window, "Load more projects");
    window
        .real_condition(
            &shell,
            "project switcher load-more failure notification",
            |_, _| failures.get() > before,
        )
        .await;
    assert_switcher_failure(window, "Couldn't load more projects");
    retry_failed_switcher(window, &shell, &failures, "Couldn't load more projects").await;
    let before = failures.get();
    window.update(|_, cx| sidebar.update(cx, |sidebar, cx| sidebar.reload(host, cx)));
    window
        .real_condition(
            &shell,
            "project switcher refresh failure notification",
            |_, _| failures.get() > before,
        )
        .await;
    assert_switcher_failure(window, "Couldn't refresh projects");
    retry_failed_switcher(window, &shell, &failures, "Couldn't refresh projects").await;
}

fn switcher_projects_fixture(
    root: &std::path::Path,
    executor: &tokio::runtime::Runtime,
) -> (
    hull_runtime::Runtime,
    crate::runtime_data::RuntimeProjectData,
    hull_core::SeatView,
) {
    // Match Runtime's canonical root spelling so Store finds the seeded project.
    let root = root.canonicalize().unwrap();
    let store = ProjectStore::open(root.join("hull.sqlite")).unwrap();
    let project = hull_core::ProjectId::new();
    let seat = hull_core::SeatId::new();
    store.create_project(project, "Project", &root).unwrap();
    let filler_count = PROJECT_PAGE_SIZE - 2;
    let names = std::iter::once("Alpha project".to_owned())
        .chain((0..filler_count).map(|index| format!("Filler project {index:03}")))
        .chain(std::iter::once("Beta project".to_owned()));
    for name in names {
        store
            .create_project(hull_core::ProjectId::new(), &name, &root.join(&name))
            .unwrap();
    }
    let runtime =
        hull_runtime::Runtime::new(store, root.join("artifacts"), vec![], vec![]).unwrap();
    executor
        .block_on(runtime.create_project(project, "Project".into(), root.to_path_buf()))
        .unwrap();
    executor
        .block_on(runtime.create_seat(project, seat, "Lead".into(), "lead".into()))
        .unwrap();
    let snapshot = executor
        .block_on(runtime.seat_view_snapshot(project, 20))
        .unwrap();
    let view = snapshot
        .seats
        .into_iter()
        .find(|view| view.seat == seat)
        .unwrap();
    let data = crate::runtime_data::RuntimeProjectData::for_test_with_data_dir(
        runtime.clone(),
        executor.handle().clone(),
        project,
        "Project",
        root.to_path_buf(),
    );
    (runtime, data, view)
}

async fn retry_failed_switcher(
    window: &mut gpui::VisualTestContext,
    shell: &gpui::Entity<AppShell>,
    failures: &std::rc::Rc<std::cell::Cell<usize>>,
    label: &str,
) {
    let before = failures.get();
    scroll_switcher_to_bottom(window);
    click_switcher_item(window, "Retry loading projects");
    window
        .real_condition(
            shell,
            "project switcher retry failure notification",
            |_, _| failures.get() > before,
        )
        .await;
    assert_switcher_failure(window, label);
}

fn scroll_switcher_to_bottom(window: &mut gpui::VisualTestContext) {
    let project_row = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .iter()
            .find(|item| item.visible() && item.role() == Some(gpui::Role::MenuItemRadio))
            .expect("visible project switcher row")
            .bounds()
    });
    window.simulate_event(gpui::ScrollWheelEvent {
        position: project_row.center(),
        delta: gpui::ScrollDelta::Pixels(point(px(0.), px(-20_000.))),
        ..Default::default()
    });
}

fn click_switcher_item(window: &mut gpui::VisualTestContext, label: &str) {
    let bounds = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .iter()
            .find(|item| item.label() == Some(label) && item.role() == Some(gpui::Role::MenuItem))
            .expect("switcher action")
            .bounds()
    });
    window.simulate_click(bounds.center(), Modifiers::default());
}

fn assert_switcher_failure(window: &mut gpui::VisualTestContext, label: &str) {
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        assert!(snapshots.iter().any(|item| item.label() == Some(label)));
        assert!(snapshots.iter().any(|item| {
            item.label() == Some("Project")
                && item.role() == Some(gpui::Role::MenuItemRadio)
                && item.checked() == Some(true)
        }));
        assert!(
            snapshots
                .iter()
                .any(|item| item.label() == Some("Appearance"))
        );
    });
}

#[gpui::test]
fn narrow_project_switcher_stays_in_the_titlebar(cx: &mut gpui::TestAppContext) {
    cx.update(|cx| {
        crate::theme::init_test_app(cx);
        cx.set_global(KeymapState::default());
    });
    let (_shell, window) = cx.add_window_view(fixture);
    window.simulate_resize(size(px(760.), px(800.)));
    let switchers = project_switcher_bounds(window);
    assert_eq!(
        switchers.len(),
        1,
        "switcher must not be duplicated in the rail"
    );
    assert!(f32::from(switchers[0].origin.y) < super::TITLEBAR_HEIGHT);
    assert!(f32::from(switchers[0].size.width) <= crate::sidebar::SIDEBAR_RAIL_WIDTH);
}

#[gpui::test]
fn narrow_sidebar_toggle_opens_overlay_and_escape_closes_it(cx: &mut gpui::TestAppContext) {
    cx.update(|cx| {
        crate::theme::init_test_app(cx);
        cx.set_global(KeymapState::default());
    });
    let (shell, window) = cx.add_window_view(fixture);
    window.simulate_resize(size(px(760.), px(800.)));
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
    });
    let toggle = window.debug_bounds("sidebar-toggle").unwrap();
    window.simulate_click(toggle.center(), Modifiers::default());
    window.update(|window, cx| {
        assert!(shell.read(cx).ui.roster.sidebar_overlay);
        window.draw(cx).clear(cx);
    });
    assert!(window.debug_bounds("rail-hull-conversation").is_some());
    window.simulate_keystrokes("escape");
    window.update(|window, cx| {
        let shell = shell.read(cx);
        assert!(!shell.ui.roster.sidebar_overlay);
        assert!(shell.sidebar_toggle_focus.is_focused(window));
    });
}

fn drag_sidebar(window: &mut gpui::VisualTestContext, intermediate: f32, target: f32) {
    let edge = window.debug_bounds("sidebar-resize").unwrap().center();
    window.simulate_mouse_down(edge, MouseButton::Left, Modifiers::default());
    window.simulate_mouse_move(
        point(px(intermediate), edge.y),
        Some(MouseButton::Left),
        Modifiers::default(),
    );
    window.simulate_mouse_move(
        point(px(target), edge.y),
        Some(MouseButton::Left),
        Modifiers::default(),
    );
    window.simulate_mouse_up(
        point(px(target), edge.y),
        MouseButton::Left,
        Modifiers::default(),
    );
}

#[gpui::test]
fn hull_chat_escape_closes_narrow_overlay_from_toggle_focus(cx: &mut gpui::TestAppContext) {
    cx.update(|cx| {
        crate::theme::init_test_app(cx);
        cx.set_global(KeymapState::default());
    });
    let (shell, window) = cx.add_window_view(fixture);
    window.simulate_resize(size(px(900.), px(800.)));
    window.update(|window, cx| {
        shell.update(cx, |shell, cx| {
            shell.set_destination(AppDestination::HullConversation, cx);
        });
        window.draw(cx).clear(cx);
    });
    let toggle = window.debug_bounds("sidebar-toggle").unwrap();
    window.simulate_click(toggle.center(), Modifiers::default());
    window.update(|window, cx| {
        assert!(shell.read(cx).ui.roster.sidebar_overlay);
        assert!(shell.read(cx).sidebar_toggle_focus.is_focused(window));
        window.draw(cx).clear(cx);
    });
    window.simulate_keystrokes("escape");
    window.update(|window, cx| {
        assert!(!shell.read(cx).ui.roster.sidebar_overlay);
        assert!(shell.read(cx).sidebar_toggle_focus.is_focused(window));
    });
}

#[gpui::test]
fn hull_chat_escape_closes_narrow_overlay_from_sidebar_row_focus(cx: &mut gpui::TestAppContext) {
    cx.update(|cx| {
        crate::theme::init_test_app(cx);
        cx.set_global(KeymapState::default());
    });
    let (shell, window) = cx.add_window_view(fixture);
    window.simulate_resize(size(px(900.), px(800.)));
    window.update(|window, cx| {
        shell.update(cx, |shell, cx| {
            shell.set_destination(AppDestination::HullConversation, cx);
        });
        window.draw(cx).clear(cx);
    });
    let toggle = window.debug_bounds("sidebar-toggle").unwrap();
    window.simulate_click(toggle.center(), Modifiers::default());
    window.update(|window, cx| window.draw(cx).clear(cx));
    let mut row_focused = false;
    for _ in 0..24 {
        row_focused = window.update(|window, cx| {
            window.focus_next(cx);
            window.draw(cx).clear(cx);
            let shell = shell.read(cx);
            shell.overlay_focus_handle.contains_focused(window, cx)
                && !shell.overlay_focus_handle.is_focused(window)
        });
        if row_focused {
            break;
        }
    }
    assert!(row_focused, "a sidebar row owns focus inside the overlay");
    window.simulate_keystrokes("escape");
    window.update(|window, cx| {
        assert!(!shell.read(cx).ui.roster.sidebar_overlay);
        assert!(shell.read(cx).sidebar_toggle_focus.is_focused(window));
    });
}

#[gpui::test]
fn crossing_wide_breakpoint_closes_narrow_sidebar_overlay(cx: &mut gpui::TestAppContext) {
    cx.update(|cx| {
        crate::theme::init_test_app(cx);
        cx.set_global(KeymapState::default());
    });
    let (shell, window) = cx.add_window_view(fixture);
    window.simulate_resize(size(px(959.), px(800.)));
    window.update(|window, cx| window.draw(cx).clear(cx));
    let toggle = window.debug_bounds("sidebar-toggle").unwrap();
    window.simulate_click(toggle.center(), Modifiers::default());
    window.update(|window, cx| {
        assert!(shell.read(cx).ui.roster.sidebar_overlay);
        window.draw(cx).clear(cx);
    });
    window.simulate_resize(size(px(960.), px(800.)));
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert!(!shell.read(cx).ui.roster.sidebar_overlay);
        assert_eq!(
            shell.read(cx).ui.roster.wide_sidebar_visibility,
            WideSidebarVisibility::Visible
        );
    });
    window.simulate_resize(size(px(959.), px(800.)));
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert!(!shell.read(cx).ui.roster.sidebar_overlay);
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|snapshot| snapshot.label() == Some("Expand sidebar (⌘\\)"))
        );
    });
}

#[gpui::test]
fn shortcut_hands_off_focus_from_narrow_overlay(cx: &mut gpui::TestAppContext) {
    cx.update(|cx| {
        crate::theme::init_test_app(cx);
        cx.set_global(KeymapState::default());
    });
    let (shell, window) = cx.add_window_view(fixture);
    window.simulate_resize(size(px(760.), px(800.)));
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
    });
    let toggle = window.debug_bounds("sidebar-toggle").unwrap();
    window.simulate_click(toggle.center(), Modifiers::default());
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
    });
    for _ in 0..24 {
        window.simulate_keystrokes("tab");
        if window.update(|window, cx| {
            shell
                .read(cx)
                .overlay_focus_handle
                .contains_focused(window, cx)
        }) {
            break;
        }
    }
    window.update(|window, cx| {
        assert!(
            shell
                .read(cx)
                .overlay_focus_handle
                .contains_focused(window, cx),
            "overlay descendant owns focus"
        )
    });
    window.simulate_keystrokes("cmd-\\");
    window.update(|window, cx| {
        let shell = shell.read(cx);
        assert!(!shell.ui.roster.sidebar_overlay);
        assert!(shell.overlay_focus_handle.is_focused(window));
    });
}

#[gpui::test]
fn sidebar_drag_clamps_and_double_click_resets_width(cx: &mut gpui::TestAppContext) {
    cx.update(|cx| {
        crate::theme::init_test_app(cx);
        cx.set_global(KeymapState::default());
    });
    let (shell, window) = cx.add_window_view(fixture);
    window.simulate_resize(size(px(1280.), px(800.)));
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
    });
    drag_sidebar(window, 280., 500.);
    window.update(|window, cx| {
        assert_eq!(
            shell.read(cx).sidebar_width,
            crate::sidebar::SIDEBAR_MAX_WIDTH
        );
        window.draw(cx).clear(cx);
    });
    drag_sidebar(window, 330., 120.);
    window.update(|window, cx| {
        assert_eq!(
            shell.read(cx).sidebar_width,
            crate::sidebar::SIDEBAR_MIN_WIDTH
        );
        window.draw(cx).clear(cx);
    });
    let edge = window.debug_bounds("sidebar-resize").unwrap().center();
    window.simulate_event(MouseDownEvent {
        position: edge,
        modifiers: Modifiers::default(),
        button: MouseButton::Left,
        click_count: 2,
        first_mouse: false,
    });
    window.simulate_event(MouseUpEvent {
        position: edge,
        modifiers: Modifiers::default(),
        button: MouseButton::Left,
        click_count: 2,
    });
    window.update(|_, cx| assert_eq!(shell.read(cx).sidebar_width, SIDEBAR_WIDTH));
}
