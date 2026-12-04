use super::*;
use crate::{sidebar::PROJECT_PAGE_SIZE, test_wait::RealCondition as _};
use gpui::{Modifiers, MouseButton, MouseDownEvent, MouseUpEvent, point, size};

#[gpui::test]
fn short_notices_fit_with_actions_at_supported_width(cx: &mut gpui::TestAppContext) {
    use crate::toast_stack::{Notice, ToastWindowExt as _};
    use gpui::{Context, Render, Window, div, prelude::*};

    struct Host;
    impl Render for Host {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().size_full()
        }
    }

    cx.update(crate::theme::init_test_app);
    for (actions, message, minimum_width) in [
        (0, "Command not added. Draft kept.", 202.),
        (1, "Previous screen saved as backup.", 209.),
        (2, "Couldn’t save shortcut settings.", 195.),
    ] {
        let (_, window) = cx.add_window_view(|window, cx| {
            let host = cx.new(|_| Host);
            gpui_kit::base::Root::new(host, window, cx)
        });
        window.simulate_resize(size(px(640.), px(480.)));
        assert!(message.chars().count() <= 32);
        window.update(|window, cx| {
            let mut notice = Notice::default().message(message);
            if actions > 0 {
                notice = notice.with_dismiss("fit-dismiss");
            }
            if actions > 1 {
                notice = notice.action(|_, _| crate::theme::toast_retry("fit-retry"));
            }
            window.push_toast(notice, cx);
            window.draw(cx).clear(cx);
            window.draw(cx).clear(cx);
        });
        let text_box = window.debug_bounds("hull-toast-message").unwrap();
        // The GPUI test text backend does not use Inter's real glyph advances.
        // Minimums round up AppKit's Inter 13 measurements for these exact strings.
        assert!(
            text_box.size.width >= px(minimum_width),
            "{actions} actions: {text_box:?}"
        );
        let targets = window.update(|window, _| {
            gpui_kit::base::test_support::snapshots(window)
                .into_iter()
                .filter(|item| matches!(item.label(), Some("Retry" | "Dismiss")))
                .map(|item| item.bounds())
                .collect::<Vec<_>>()
        });
        assert!(
            text_box.size.height <= px(18.),
            "{actions} actions: {text_box:?}"
        );
        assert_eq!(targets.len(), actions);
        assert!(targets.iter().all(|target| target.size.height == px(28.)));
    }
}

#[gpui::test]
async fn project_home_tab_reveals_missions_and_inbox_in_short_window(
    cx: &mut gpui::TestAppContext,
) {
    cx.executor().allow_parking();
    cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let executor = tokio::runtime::Runtime::new().unwrap();
    let (_runtime, data, seat) = seat_fixture(root.path(), &executor);
    let project = seat.project;
    let (shell, window, _shell_root) = mount_roster_shell(cx).await;
    window.simulate_resize(size(px(760.), px(480.)));
    window.update(|window, cx| {
        shell.update(cx, |shell, cx| {
            mount_seat_project(shell, data, seat, window, cx);
            let home = shell.project_home.as_mut().unwrap();
            home.needs_you = crate::project_home::ProjectHomeSection::Ready(11);
            home.active_work = crate::project_home::ProjectHomeSection::Ready(
                hull_runtime::ProjectActiveWorkSnapshot {
                    project,
                    items: Vec::new(),
                    has_more: false,
                    seat_snapshot: Err(hull_core::ViewError::Unavailable),
                },
            );
            home.mission_tree =
                crate::project_home::ProjectHomeSection::Ready(hull_core::ProjectMissionSnapshot {
                    project,
                    missions: (0..10)
                        .map(|index| hull_core::ProjectMission {
                            id: hull_core::MissionId::new(),
                            name: format!("Mission {index}"),
                            goal: None,
                            done_condition: None,
                            needs_you_count: 0,
                            slices: Vec::new(),
                        })
                        .collect(),
                });
            shell.set_destination(AppDestination::ProjectHome, cx);
            cx.notify();
        });
        window.draw(cx).clear(cx);
        let focus = shell.read(cx).project_home_title_focus.clone();
        focus.focus(window, cx);
    });
    let mut missions = 0;
    let mut inbox = false;
    for _ in 0..40 {
        window.simulate_keystrokes("tab");
        let focused = window.update(|window, cx| {
            window.draw(cx).clear(cx);
            window.draw(cx).clear(cx);
            gpui_kit::base::test_support::snapshots(window)
                .into_iter()
                .find(|item| {
                    item.focused() == Some(true)
                        && item.label().is_some_and(|label| {
                            label.starts_with("Mission: ") || label == "11 waiting in Inbox"
                        })
                })
                .map(|item| (item.label().unwrap().to_owned(), item.bounds()))
        });
        if let Some((label, bounds)) = focused {
            assert!(
                bounds.top() >= px(0.) && bounds.bottom() <= px(480.),
                "{label} outside viewport: {bounds:?}"
            );
            if label.starts_with("Mission: ") {
                missions += 1;
            } else {
                inbox = true;
                break;
            }
        }
    }
    assert_eq!(missions, 10, "Tab reaches every mission");
    assert!(inbox, "Tab reaches Inbox");
    let before = window.debug_bounds("project-home-inbox").unwrap();
    window.simulate_mouse_move(point(px(200.), px(210.)), None, Modifiers::default());
    window.update(|window, cx| {
        let event = gpui::ScrollWheelEvent {
            position: point(px(200.), px(210.)),
            delta: gpui::ScrollDelta::Pixels(point(px(0.), px(500.))),
            ..Default::default()
        };
        window.dispatch_event(gpui::InputEvent::to_platform_input(event), cx);
        window.draw(cx).clear(cx);
        window.draw(cx).clear(cx);
    });
    let after = window.debug_bounds("project-home-inbox").unwrap();
    assert!(
        after.top() > before.top(),
        "wheel remains free while Inbox is focused"
    );
}

#[gpui::test]
async fn project_home_wheel_reveals_inbox_after_overflowing_work(cx: &mut gpui::TestAppContext) {
    cx.executor().allow_parking();
    cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let executor = tokio::runtime::Runtime::new().unwrap();
    let (_runtime, data, seat) = seat_fixture(root.path(), &executor);
    let project = seat.project;
    let (shell, window, _shell_root) = mount_roster_shell(cx).await;
    window.simulate_resize(size(px(760.), px(480.)));
    window.update(|window, cx| {
        shell.update(cx, |shell, cx| {
            mount_seat_project(shell, data, seat, window, cx);
            let home = shell.project_home.as_mut().unwrap();
            home.needs_you = crate::project_home::ProjectHomeSection::Ready(11);
            home.active_work = crate::project_home::ProjectHomeSection::Ready(
                hull_runtime::ProjectActiveWorkSnapshot {
                    project,
                    items: Vec::new(),
                    has_more: false,
                    seat_snapshot: Err(hull_core::ViewError::Unavailable),
                },
            );
            home.mission_tree =
                crate::project_home::ProjectHomeSection::Ready(hull_core::ProjectMissionSnapshot {
                    project,
                    missions: (0..10)
                        .map(|index| hull_core::ProjectMission {
                            id: hull_core::MissionId::new(),
                            name: format!("Mission {index}"),
                            goal: None,
                            done_condition: None,
                            needs_you_count: 0,
                            slices: Vec::new(),
                        })
                        .collect(),
                });
            shell.set_destination(AppDestination::ProjectHome, cx);
            cx.notify();
        });
        window.draw(cx).clear(cx);
    });
    let before = window.debug_bounds("project-home-inbox").unwrap();
    assert!(before.bottom() > px(480.));
    window.simulate_mouse_move(point(px(200.), px(210.)), None, Modifiers::default());
    window.update(|window, cx| {
        let event = gpui::ScrollWheelEvent {
            position: point(px(200.), px(210.)),
            delta: gpui::ScrollDelta::Pixels(point(px(0.), px(-1000.))),
            ..Default::default()
        };
        window.dispatch_event(gpui::InputEvent::to_platform_input(event), cx);
        window.draw(cx).clear(cx);
    });
    let after = window.debug_bounds("project-home-inbox").unwrap();
    assert!(
        after.top() < before.top(),
        "wheel must move the Inbox row: {before:?} then {after:?}"
    );
    assert!(
        after.bottom() <= px(480.),
        "Inbox must be reachable: {after:?}"
    );
}

pub(super) async fn mount_roster_shell(
    cx: &mut gpui::TestAppContext,
) -> (
    gpui::Entity<AppShell>,
    &mut gpui::VisualTestContext,
    tempfile::TempDir,
) {
    cx.executor().allow_parking();
    let root = tempfile::tempdir().expect("scratch shell data");
    let (shell, window) = mount_roster_shell_at(cx, root.path()).await;
    (shell, window, root)
}

pub(super) async fn mount_roster_shell_at<'a>(
    cx: &'a mut gpui::TestAppContext,
    root: &std::path::Path,
) -> (gpui::Entity<AppShell>, &'a mut gpui::VisualTestContext) {
    cx.executor().allow_parking();
    let launch = roster_launch(root);
    let slot = std::rc::Rc::new(std::cell::RefCell::new(None));
    let mounted = slot.clone();
    let (_, window) = cx.add_window_view(move |window, cx| {
        let shell = cx.new(|cx| AppShell::new(window, cx, launch));
        *mounted.borrow_mut() = Some(shell.clone());
        gpui_kit::base::Root::new(shell, window, cx)
    });
    let shell = slot.borrow().clone().expect("mounted shell");
    restore_and_set_roster(&shell, window).await;
    (shell, window)
}

fn roster_launch(root: &std::path::Path) -> crate::launch::AppLaunch {
    let shell = super::startup_tests::controlled_shell(root, "exec /bin/sh -c \"$3\"");
    super::startup_tests::scratch_launch(root, &shell)
}

async fn restore_and_set_roster(
    shell: &gpui::Entity<AppShell>,
    window: &mut gpui::VisualTestContext,
) {
    window
        .real_condition(shell, "scratch shell restored", |shell, _| {
            shell.runtime_host.is_some() && shell.destination_restore_finished
        })
        .await;
    window.update(|_, cx| {
        shell.update(cx, |shell, cx| {
            shell.snapshot =
                crate::view_model::fixture_snapshot(crate::view_model::CaptureState::Populated);
            shell.set_destination(AppDestination::Seats, cx);
            cx.notify();
        })
    });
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

async fn full_shell_window(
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
    let launch = roster_launch(app_root.path());
    let (window_handle, shell) = test_cx
        .update(|cx| {
            gpui_kit::open_window(gpui::WindowOptions::default(), cx, move |window, cx| {
                cx.new(|cx| AppShell::new(window, cx, launch))
            })
        })
        .expect("full Shell window opens");
    let mut window = gpui::VisualTestContext::from_window(window_handle, test_cx);
    window.simulate_resize(size(px(1280.), px(800.)));
    restore_and_set_roster(&shell, &mut window).await;
    (app_root, shell, window)
}

#[gpui::test]
async fn palette_secondary_outside_click_dismisses_without_navigating(
    test_cx: &mut gpui::TestAppContext,
) {
    let (_root, shell, mut window) = full_shell_window(test_cx).await;
    let (previous_focus, destination) = window.update(|window, cx| {
        shell.update(cx, |shell, cx| {
            shell.sidebar_toggle_focus.focus(window, cx);
            let focus = shell.sidebar_toggle_focus.clone();
            let destination = shell.destination;
            shell.open_palette(window, cx);
            (focus, destination)
        })
    });
    window.update(|window, cx| window.draw(cx).clear(cx));
    let inside = point(px(365.), px(148.));
    window.simulate_mouse_down(inside, MouseButton::Right, Modifiers::default());
    window.simulate_mouse_up(inside, MouseButton::Right, Modifiers::default());
    assert!(window.update(|_, cx| shell.read(cx).palette_is_open(cx)));
    let outside = point(px(10.), px(400.));
    window.simulate_mouse_down(outside, MouseButton::Right, Modifiers::default());
    window.simulate_mouse_up(outside, MouseButton::Right, Modifiers::default());
    window.update(|window, cx| {
        let shell = shell.read(cx);
        assert!(!shell.palette_is_open(cx));
        assert_eq!(shell.destination, destination);
        assert!(previous_focus.is_focused(window));
    });
}

async fn full_shell_with_test_host(
    test_cx: &mut gpui::TestAppContext,
) -> (
    tempfile::TempDir,
    tempfile::TempDir,
    crate::runtime_data::RuntimeHost,
    gpui::Entity<AppShell>,
    gpui::VisualTestContext,
) {
    let (app_root, shell, mut window) = full_shell_window(test_cx).await;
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
    let (shell, window, _shell_root) = mount_roster_shell(test_cx).await;
    let host = data.host_data();
    window.simulate_resize(size(px(1280.), px(800.)));
    window.update(|window, cx| {
        shell.update(cx, |shell, cx| {
            mount_seat_project(shell, data, seat, window, cx);
            shell
                .sidebar
                .update(cx, |sidebar, cx| sidebar.reload(host, cx));
            shell.project_home.as_mut().unwrap().lead_designation =
                crate::project_home::ProjectHomeSection::Ready(hull_core::ProjectLeadDesignation {
                    state: hull_core::ProjectLeadState::Designated,
                    seat: Some(target.seat),
                });
        });
        window.draw(cx).clear(cx);
    });
    let sidebar = window.update(|_, cx| shell.read(cx).sidebar.clone());
    let project_root = std::fs::canonicalize(root.path()).unwrap();
    window
        .condition(&sidebar, |sidebar, _| {
            sidebar.projects().iter().any(|project| {
                project.id == target.project.unwrap() && project.root == project_root
            })
        })
        .await;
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
        .condition(&shell, |shell, cx| {
            shell
                .active_seat_view(cx)
                .is_some_and(|view| view.read(cx).target() == target)
        })
        .await;
}

#[gpui::test]
async fn project_navigation_from_open_model_menu_keeps_hidden_composer_unfocused(
    cx: &mut gpui::TestAppContext,
) {
    cx.executor().allow_parking();
    cx.update(crate::theme::init_test_app);
    cx.update(|cx| cx.set_global(KeymapState::default()));
    let root = tempfile::tempdir().unwrap();
    let executor = tokio::runtime::Runtime::new().unwrap();
    let provider = std::sync::Arc::new(hull_runtime::testing::ScriptedProvider::new(vec![]));
    let (_runtime, data, _target, seat, _) =
        crate::seat_view::tests::catalog::scripted_model_fixture(root.path(), &executor, provider);
    let host = data.host_data();
    let project = seat.project;
    let (shell, window, _shell_root) = mount_roster_shell(cx).await;
    window.simulate_resize(size(px(1280.), px(480.)));
    let view = window.update(|window, cx| {
        shell.update(cx, |shell, cx| {
            mount_seat_project(shell, data, seat, window, cx);
            shell
                .sidebar
                .update(cx, |sidebar, cx| sidebar.reload(host, cx));
            shell.set_destination(AppDestination::Seats, cx);
            shell.selected_index = Some(0);
            shell.sync_seat_view(window, cx);
            shell.active_seat_view(cx).unwrap().clone()
        })
    });
    let sidebar = window.update(|_, cx| shell.read(cx).sidebar.clone());
    window
        .condition(&sidebar, |sidebar, _| {
            sidebar.projects().iter().any(|item| item.id == project)
        })
        .await;
    window.update(|window, cx| {
        window.activate_window();
        view.update(cx, |view, cx| view.focus_composer(window, cx));
        window.draw(cx).clear(cx);
    });
    let project_row = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|item| {
                item.visible()
                    && item.role() == Some(gpui::Role::Button)
                    && item.label() == Some("Project Project")
            })
            .expect("visible Project sidebar button")
            .bounds()
    });
    let trigger = window.debug_bounds("model-menu-trigger-button").unwrap();
    window.simulate_click(trigger.center(), Modifiers::default());
    crate::notification_test_support::wait_for_rendered_view(
        window,
        std::time::Duration::from_secs(5),
        |items| {
            items
                .iter()
                .any(|item| item.visible() && item.label() == Some("Manage providers…"))
        },
    )
    .await;
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        assert!(
            crate::seat_view::tests::model_menu_contains_focus(view.read(cx), window, cx),
            "ModelMenu holds focus"
        );
        assert!(!shell.read(cx).focus_handle.is_focused(window));
        assert!(!view.read(cx).composer_contains_focus(window, cx));
    });

    window.simulate_click(project_row.center(), Modifiers::default());
    window.update(|window, cx| {
        assert_eq!(shell.read(cx).destination, AppDestination::ProjectHome);
        assert!(shell.read(cx).focus_handle.is_focused(window));
        assert!(!view.read(cx).composer_contains_focus(window, cx));
        window.draw(cx).clear(cx);
    });
    window.update(|window, cx| {
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        assert_eq!(shell.read(cx).destination, AppDestination::ProjectHome);
        assert!(shell.read(cx).focus_handle.is_focused(window));
        assert!(
            !view.read(cx).composer_contains_focus(window, cx),
            "deferred model-menu restoration must not refocus the hidden composer"
        );
    });
}

#[gpui::test]
async fn lead_chat_retries_a_failed_lead_read(test_cx: &mut gpui::TestAppContext) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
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
    let (shell, window, _shell_root) = mount_roster_shell(test_cx).await;
    window.update(|window, cx| {
        shell.update(cx, |shell, cx| {
            mount_seat_project(shell, data, seat, window, cx);
            drop(shell.project_home_task.take());
            shell.project_home.as_mut().unwrap().lead_designation =
                crate::project_home::ProjectHomeSection::Failed(
                    crate::runtime_data::ProjectLoadError::Busy,
                );
            shell.open_lead_chat(window, cx);
            assert!(shell.project_home_task.is_some());
        });
    });
    window
        .condition(&shell, |shell, cx| {
            shell
                .active_seat_view(cx)
                .is_some_and(|view| view.read(cx).target() == target)
        })
        .await;
}

#[gpui::test]
async fn project_home_retries_failed_lead_read_without_resetting_other_sections(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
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
    let expected_lead = seat.seat;
    let (shell, window, _shell_root) = mount_roster_shell(test_cx).await;
    let selection = window.update(|window, cx| {
        shell.update(cx, |shell, cx| {
            mount_seat_project(shell, data, seat, window, cx);
            drop(shell.project_home_task.take());
            shell.set_destination(AppDestination::ProjectHome, cx);
            let home = shell.project_home.as_mut().unwrap();
            home.lead_designation = crate::project_home::ProjectHomeSection::Failed(
                crate::runtime_data::ProjectLoadError::Busy,
            );
            let selection = home.selection;
            shell.pending_lead_chat = Some((selection.project(), AppDestination::ProjectHome));
            shell.finish_pending_lead_chat(selection.project(), window, cx);
            selection
        })
    });
    let retry = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        assert!(snapshots.iter().any(|item| item.visible()
            && item.role() == Some(gpui::Role::Status)
            && item.label() == Some("Couldn’t load the project lead.")));
        let retries: Vec<_> = snapshots
            .iter()
            .filter(|item| item.visible() && item.label() == Some("Retry loading project lead"))
            .collect();
        assert_eq!(retries.len(), 1);
        retries[0].bounds().center()
    });
    window.simulate_click(retry, Modifiers::default());
    window
        .real_condition(&shell, "lead retry restored the designation", |shell, _| {
            shell.lead_read_failure.is_none()
                && shell.project_home.as_ref().is_some_and(|home| {
                    matches!(&home.lead_designation, crate::project_home::ProjectHomeSection::Ready(lead) if lead.seat == Some(expected_lead))
                })
        })
        .await;
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item.visible() && item.label() == Some("Message lead"))
        );
        let shell = shell.read(cx);
        let home = shell.project_home.as_ref().unwrap();
        assert_eq!(home.selection, selection);
        assert!(matches!(
            home.seats,
            crate::project_home::ProjectHomeSection::Ready(_)
        ));
        assert!(shell.project_home_task.is_none());
        assert_eq!(shell.destination, AppDestination::ProjectHome);
        assert!(shell.pending_lead_command.is_none());
    });
}

#[gpui::test]
async fn failed_palette_lead_read_keeps_exact_draft_without_overwriting_new_input(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let (runtime, data, seat) = seat_fixture(root.path(), &executor);
    let mut admitted = hull_runtime::testing::run_starts(&runtime);
    let project = seat.project;
    let (shell, window, _shell_root) = mount_roster_shell(test_cx).await;
    let palette = window.update(|window, cx| {
        shell.update(cx, |shell, cx| {
            mount_seat_project(shell, data.clone(), seat, window, cx);
            drop(shell.project_home_task.take());
            shell.set_destination(AppDestination::ProjectHome, cx);
            shell.open_palette(window, cx);
            shell.palette.clone().unwrap()
        })
    });
    let query = "/review  --base main ";
    window.update(|_, cx| {
        palette.update(cx, |_, cx| {
            cx.emit(crate::palette::PaletteEvent::Execute {
                id: crate::palette::PaletteResultId::PromptCommand("review".to_owned()),
                keyboard_navigation: true,
                query: query.to_owned(),
            })
        });
    });
    let draft = window.update(|window, cx| {
        shell.update(cx, |shell, cx| {
            drop(shell.project_home_task.take());
            shell.project_home.as_mut().unwrap().lead_designation =
                crate::project_home::ProjectHomeSection::Failed(
                    crate::runtime_data::ProjectLoadError::Busy,
                );
            let draft = shell.pending_palette_draft.clone().unwrap();
            shell.finish_pending_lead_chat(project, window, cx);
            assert!(shell.pending_lead_command.is_none());
            assert!(!shell.palette_is_open(cx));
            shell.open_palette(window, cx);
            draft
        })
    });
    let second_query = "/removed  important argument";
    let second = std::rc::Rc::new(crate::palette::PaletteDraft::new(&data, second_query));
    window.update(|_, cx| {
        palette.update(cx, |palette, cx| {
            palette.retain_command_draft(second.clone(), cx)
        });
    });
    window
        .real_condition(&palette, "saved draft became available", |palette, cx| {
            palette.can_return_command_draft(&draft, cx)
        })
        .await;
    window.simulate_input("newer input");
    window.update(|_, cx| {
        palette.update(cx, |_, cx| {
            cx.emit(crate::palette::PaletteEvent::ReturnDraft(draft.clone()))
        });
    });
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item.value() == Some("newer input"))
        );
    });
    window.simulate_keystrokes("cmd-a");
    window.simulate_keystrokes("backspace");
    window
        .real_condition(
            &palette,
            "empty search admits saved draft",
            |palette, cx| palette.can_return_command_draft(&draft, cx),
        )
        .await;
    window.update(|_, cx| {
        shell.update(cx, |shell, _| {
            shell.runtime_data = Some(data.for_project(hull_core::ProjectId::new(), "Other"))
        });
        palette.update(cx, |_, cx| {
            cx.emit(crate::palette::PaletteEvent::ReturnDraft(draft.clone()))
        });
    });
    assert!(window.update(|_, cx| palette.read(cx).can_return_command_draft(&draft, cx)));
    window.update(|_, cx| {
        shell.update(cx, |shell, _| shell.runtime_data = Some(data.clone()));
    });
    let button = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .iter()
            .find(|item| item.visible() && item.label() == Some("Return to draft"))
            .unwrap()
            .bounds()
            .center()
    });
    window.simulate_click(button, Modifiers::default());
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item.value() == Some(query) && item.focused() == Some(true))
        );
        let shell = shell.read(cx);
        assert_eq!(shell.destination, AppDestination::ProjectHome);
        assert!(shell.pending_lead_command.is_none());
    });
    window.simulate_keystrokes("cmd-a");
    window.simulate_keystrokes("backspace");
    window
        .real_condition(&palette, "second draft remains reachable", |palette, cx| {
            palette.can_return_command_draft(&second, cx)
        })
        .await;
    let button = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .iter()
            .find(|item| item.visible() && item.label() == Some("Return to draft"))
            .unwrap()
            .bounds()
            .center()
    });
    window.simulate_click(button, Modifiers::default());
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item.value() == Some(second_query))
        );
    });
    assert!(matches!(
        admitted.try_recv(),
        Err(tokio::sync::broadcast::error::TryRecvError::Empty)
    ));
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
    let shell_root = tempfile::tempdir().unwrap();
    let launch = roster_launch(shell_root.path());
    let slot = std::rc::Rc::new(std::cell::RefCell::new(None));
    let mounted = slot.clone();
    let (_, window) = test_cx.add_window_view(move |window, cx| {
        let shell = cx.new(|cx| AppShell::new(window, cx, launch));
        *mounted.borrow_mut() = Some(shell.clone());
        gpui_kit::base::Root::new(shell, window, cx)
    });
    let shell = slot.borrow().clone().expect("mounted shell");
    restore_and_set_roster(&shell, window).await;
    window.update(|window, cx| {
        shell.update(cx, |shell, cx| {
            mount_seat_project(shell, data, seat, window, cx);
            shell.project_home.as_mut().unwrap().lead_designation =
                crate::project_home::ProjectHomeSection::Ready(hull_core::ProjectLeadDesignation {
                    state: hull_core::ProjectLeadState::Uninitialized,
                    seat: None,
                });
            shell.set_destination(AppDestination::ProjectHome, cx);
            shell.focus_handle.focus(window, cx);
        });
        window.draw(cx).clear(cx);
    });
    window.simulate_keystrokes("cmd-n");
    window.update(|window, cx| {
        use crate::toast_stack::ToastWindowExt as _;
        assert_eq!(window.toasts(cx).len(), 1);
    });
    window
        .condition(&shell, |shell, _| {
            !shell.load_in_flight && !shell.load_pending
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
async fn sidebar_toggle_preserves_keyboard_focus_and_button_restores_its_focus(
    cx: &mut gpui::TestAppContext,
) {
    cx.update(|cx| {
        crate::theme::init_test_app(cx);
        cx.set_global(KeymapState::default());
    });
    let (shell, window, _shell_root) = mount_roster_shell(cx).await;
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
    let runtime = executor
        .block_on(hull_runtime::Runtime::open_local(root))
        .unwrap();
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
async fn retained_home_title_double_click_does_not_open_rename_after_leaving_home(
    cx: &mut gpui::TestAppContext,
) {
    use gpui::InputEvent as _;

    let (_app_root, shell, mut window) = full_shell_window(cx).await;
    let root = tempfile::tempdir().unwrap();
    let executor = tokio::runtime::Runtime::new().unwrap();
    let (runtime, data, seat) = seat_fixture(root.path(), &executor);
    let project = seat.project;
    window.update(|window, cx| {
        shell.update(cx, |shell, cx| {
            mount_seat_project(shell, data, seat, window, cx);
            shell.set_destination(AppDestination::ProjectHome, cx);
        });
        window.draw(cx).clear(cx);
    });
    let position = window.debug_bounds("project-home-title").unwrap().center();
    for leave_home in [true, false] {
        window.update(|window, cx| {
            window.dispatch_event(
                MouseDownEvent {
                    position,
                    modifiers: Modifiers::default(),
                    button: MouseButton::Left,
                    click_count: 2,
                    first_mouse: false,
                }
                .to_platform_input(),
                cx,
            );
            if leave_home {
                shell.update(cx, |shell, cx| shell.open_settings(window, cx));
                assert_eq!(shell.read(cx).destination, AppDestination::Settings);
            }
            window.dispatch_event(
                MouseUpEvent {
                    position,
                    modifiers: Modifiers::default(),
                    button: MouseButton::Left,
                    click_count: 2,
                }
                .to_platform_input(),
                cx,
            );
            assert_eq!(
                shell.read(cx).rename_project,
                (!leave_home).then_some(project)
            );
            if leave_home {
                shell.update(cx, |shell, cx| {
                    shell.set_destination(AppDestination::ProjectHome, cx)
                });
                window.draw(cx).clear(cx);
            }
        });
    }
    executor
        .block_on(runtime.shutdown(hull_runtime::ShutdownMode::Drain))
        .unwrap();
}

#[gpui::test]
async fn project_mission_and_slice_rows_open_with_keyboard(test_cx: &mut gpui::TestAppContext) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let executor = tokio::runtime::Runtime::new().unwrap();
    let (_runtime, data, seat) = seat_fixture(root.path(), &executor);
    let project = seat.project;
    let mission = hull_core::MissionId::new();
    let slice = hull_core::SliceId::new();
    let scope = hull_core::Scope::new(project, Some(mission), None).unwrap();
    let slice_scope = hull_core::Scope::new(project, Some(mission), Some(slice)).unwrap();
    let tree = hull_core::ProjectMissionSnapshot {
        project,
        missions: vec![hull_core::ProjectMission {
            id: mission,
            name: "Release".into(),
            goal: None,
            done_condition: None,
            needs_you_count: 1,
            slices: vec![hull_core::ProjectSlice {
                id: slice,
                name: "Triage".into(),
                needs_you_count: 1,
            }],
        }],
    };
    let (shell, window, _shell_root) = mount_roster_shell(test_cx).await;
    window.simulate_resize(size(px(1280.), px(800.)));
    window.update(|window, cx| {
        shell.update(cx, |shell, cx| {
            mount_seat_project(shell, data, seat, window, cx);
            let home = shell.project_home.as_mut().unwrap();
            home.active_work = crate::project_home::ProjectHomeSection::Ready(
                hull_runtime::ProjectActiveWorkSnapshot {
                    project,
                    items: Vec::new(),
                    has_more: false,
                    seat_snapshot: Err(hull_core::ViewError::Unavailable),
                },
            );
            home.mission_tree = crate::project_home::ProjectHomeSection::Ready(tree.clone());
            shell.set_destination(AppDestination::ProjectHome, cx);
            shell.focus_handle.focus(window, cx);
        });
        window.draw(cx).clear(cx);
    });
    assert!(focus_visible_label(window, "Mission: Release").await);
    window.simulate_keystrokes("enter");
    window.update(|_, cx| {
        shell.update(cx, |shell, cx| {
            assert_eq!(shell.destination, AppDestination::ProjectScope(scope));
            drop(shell.project_home_task.take());
            shell.project_home.as_mut().unwrap().mission_tree =
                crate::project_home::ProjectHomeSection::Ready(tree);
            cx.notify();
        });
    });
    assert!(focus_visible_label(window, "Open slice Triage, 1 waiting on you").await);
    window.simulate_keystrokes("enter");
    window.update(|_, cx| {
        assert_eq!(
            shell.read(cx).destination,
            AppDestination::ProjectScope(slice_scope)
        );
    });
}

pub(crate) async fn mount_compact_seat_shell(
    cx: &mut gpui::TestAppContext,
    data: crate::runtime_data::RuntimeProjectData,
    seat: hull_core::SeatView,
) -> (
    gpui::Entity<SeatViewEntity>,
    &mut gpui::VisualTestContext,
    tempfile::TempDir,
) {
    let (shell, window, root) = mount_roster_shell(cx).await;
    window.simulate_resize(size(px(760.), px(480.)));
    let view = window.update(|window, cx| {
        shell.update(cx, |shell, cx| {
            shell.runtime_host = None;
            mount_seat_project(shell, data, seat, window, cx);
            shell.set_destination(AppDestination::Seats, cx);
            shell.selected_index = Some(0);
            shell.sync_seat_view(window, cx);
            shell.active_seat_view(cx).unwrap().clone()
        })
    });
    window.update(|window, cx| window.draw(cx).clear(cx));
    (view, window, root)
}

#[gpui::test]
async fn compact_chat_notice_uses_an_unobstructed_shell_slot(cx: &mut gpui::TestAppContext) {
    use crate::toast_stack::{Notice, ToastWindowExt as _};

    cx.executor().allow_parking();
    cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let executor = tokio::runtime::Runtime::new().unwrap();
    let (_runtime, data, seat) = seat_fixture(root.path(), &executor);
    let (_view, window, _shell_root) = mount_compact_seat_shell(cx, data, seat).await;
    let transcript = window.debug_bounds("transcript-view").unwrap();
    let composer = window.debug_bounds("composer-surface").unwrap();
    window.update(|window, cx| {
        window.push_toast(
            Notice::default()
                .message("Couldn’t load models.")
                .with_dismiss("compact-shelf-dismiss")
                .persistent(),
            cx,
        );
        window.draw(cx).clear(cx);
        window.draw(cx).clear(cx);
    });
    assert_eq!(window.debug_bounds("transcript-view"), Some(transcript));
    assert_eq!(window.debug_bounds("composer-surface"), Some(composer));
    let toast = window.debug_bounds("hull-toast-pill").unwrap();
    let shelf = window.debug_bounds("hull-toasts-flow-scroll").unwrap();
    let (dismiss, obstructions, actionable) = window.update(|window, cx| {
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        let root = window.root::<gpui_kit::base::Root>().flatten().unwrap();
        let root = root.read(cx);
        (
            snapshots
                .into_iter()
                .find(|item| item.label() == Some("Dismiss") && item.visible())
                .unwrap()
                .bounds(),
            root.content_obstructions().to_vec(),
            root.actionable_bounds().to_vec(),
        )
    });
    assert!(shelf.contains(&dismiss.center()));
    assert!(!obstructions.is_empty(), "painted content remains measured");
    for (bounds, _) in obstructions {
        assert!(
            shelf.bottom() + px(12.) <= bounds.top() || bounds.bottom() + px(12.) <= shelf.top(),
            "notice shelf overlaps painted content: {shelf:?}, {bounds:?}"
        );
    }
    for bounds in actionable {
        if !shelf.contains(&bounds.center()) {
            assert!(
                !shelf.intersects(&bounds),
                "notice shelf overlaps a persistent action: {shelf:?}, {bounds:?}"
            );
        }
    }
    assert!(
        shelf.bottom() + px(12.) <= composer.top() || composer.bottom() + px(12.) <= shelf.top(),
        "notice shelf overlaps composer: {shelf:?}, {composer:?}"
    );
    assert!(toast.size.height <= px(56.));
    window.simulate_click(dismiss.center(), Modifiers::default());
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.draw(cx).clear(cx);
    });
    assert_eq!(window.debug_bounds("transcript-view"), Some(transcript));
    assert_eq!(window.debug_bounds("composer-surface"), Some(composer));
}

#[gpui::test]
async fn compact_chat_notice_overlay_keeps_multiple_actions_reachable(
    cx: &mut gpui::TestAppContext,
) {
    use crate::toast_stack::{Notice, ToastWindowExt as _};
    use std::time::Duration;

    let clock = cx.executor();
    clock.allow_parking();
    cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let executor = tokio::runtime::Runtime::new().unwrap();
    let (_runtime, data, seat) = seat_fixture(root.path(), &executor);
    let (shell, window, _shell_root) = mount_roster_shell(cx).await;
    window.simulate_resize(size(px(760.), px(480.)));
    window.update(|window, cx| {
        shell.update(cx, |shell, cx| {
            mount_seat_project(shell, data, seat, window, cx);
            shell.set_destination(AppDestination::Seats, cx);
            shell.selected_index = Some(0);
            shell.sync_seat_view(window, cx);
        });
        window.draw(cx).clear(cx);
    });
    let transcript = window.debug_bounds("transcript-view").unwrap();
    let composer = window.debug_bounds("composer-surface").unwrap();
    window.update(|window, cx| {
        window.push_toast(
            Notice::default()
                .message("First notice")
                .persistent()
                .action(|_, _| {
                    gpui_component::button::Button::new("compact-chat-retry")
                        .label("Retry")
                        .on_click(|_, _, _| {})
                }),
            cx,
        );
        window.push_toast(
            Notice::default()
                .message("Second notice")
                .persistent()
                .with_dismiss("compact-chat-dismiss"),
            cx,
        );
        window.draw(cx).clear(cx);
    });
    window.run_until_parked();
    clock.advance_clock(Duration::from_secs(1));
    window.run_until_parked();
    window.update(|window, cx| {
        for _ in 0..4 {
            window.draw(cx).clear(cx);
        }
    });
    let shelf = window.debug_bounds("hull-toasts-flow-scroll").unwrap();
    assert!(shelf.size.height > px(48.));
    assert_eq!(window.debug_bounds("transcript-view"), Some(transcript));
    assert_eq!(window.debug_bounds("composer-surface"), Some(composer));
    let actions = window.update(|window, _| {
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        ["Retry", "Dismiss"].map(|label| {
            snapshots
                .iter()
                .find(|item| item.label() == Some(label))
                .unwrap()
                .bounds()
        })
    });
    for bounds in actions {
        assert!(
            bounds.top() >= shelf.top() && bounds.bottom() <= shelf.bottom(),
            "action must be fully visible inside the shelf: {bounds:?}, {shelf:?}"
        );
    }
    for label in ["Retry", "Dismiss"] {
        assert!(
            (0..40).any(|_| {
                window.simulate_keystrokes("tab");
                window.update(|window, cx| {
                    window.draw(cx).clear(cx);
                    gpui_kit::base::test_support::snapshots(window)
                        .into_iter()
                        .any(|item| {
                            item.label() == Some(label)
                                && item.focused() == Some(true)
                                && item.bounds().top() >= shelf.top()
                                && item.bounds().bottom() <= shelf.bottom()
                        })
                })
            }),
            "{label} must be keyboard reachable inside the shelf"
        );
    }
}

#[gpui::test]
async fn failed_seat_mount_does_not_relabel_the_previous_view(test_cx: &mut gpui::TestAppContext) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let executor = tokio::runtime::Runtime::new().unwrap();
    let (_runtime, data, seat) = seat_fixture(root.path(), &executor);
    let (shell, window, _shell_root) = mount_roster_shell(test_cx).await;
    window.update(|window, cx| {
        shell.update(cx, |shell, cx| {
            mount_seat_project(shell, data, seat.clone(), window, cx);
            shell.set_destination(AppDestination::Seats, cx);
            shell.selected_index = Some(0);
            shell.sync_seat_view(window, cx);
            let previous = shell.active_seat_view(cx).unwrap().clone();
            let original_target = previous.read(cx).target();
            let mut invalid = seat;
            invalid.project = hull_core::ProjectId::new();
            shell.snapshot.seats.push(invalid);
            shell.selected_index = Some(1);
            shell.sync_seat_view(window, cx);
            assert_eq!(
                shell.new_work_notice.as_deref(),
                Some("Invalid seat view target")
            );
            assert_eq!(shell.seat_view.as_ref(), Some(&previous));
            assert_eq!(previous.read(cx).target(), original_target);
            assert!(shell.active_seat_view(cx).is_none());
        });
        window.draw(cx).clear(cx);
    });
    assert!(window.debug_bounds("seat-unavailable").is_some());
    window
        .executor()
        .advance_clock(std::time::Duration::from_secs(9));
    window.run_until_parked();
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert_eq!(
            shell.read(cx).new_work_notice.as_deref(),
            Some("Invalid seat view target")
        );
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| {
                    item.role() == Some(gpui::Role::Status)
                        && item.label() == Some("Invalid seat view target")
                        && item.visible()
                }),
            "the unresolved error remains visible after the toast interval"
        );
    });
}

#[gpui::test]
async fn settings_return_keeps_the_mounted_seat_draft_and_focus(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    test_cx.update(|cx| cx.set_global(KeymapState::default()));
    let root = tempfile::tempdir().unwrap();
    let executor = tokio::runtime::Runtime::new().unwrap();
    let (_runtime, data, seat) = seat_fixture(root.path(), &executor);
    let (shell, window, _shell_root) = mount_roster_shell(test_cx).await;
    window.simulate_resize(size(px(1280.), px(800.)));
    let (view, target, focus) = window.update(|window, cx| {
        shell.update(cx, |shell, cx| {
            mount_seat_project(shell, data, seat, window, cx);
            shell.set_destination(AppDestination::Seats, cx);
            shell.selected_index = Some(0);
            shell.sync_seat_view(window, cx);
        });
        let view = shell.read(cx).active_seat_view(cx).unwrap().clone();
        window.draw(cx).clear(cx);
        view.update(cx, |view, cx| view.focus_composer(window, cx));
        window.draw(cx).clear(cx);
        let target = view.read(cx).target();
        (view, target, window.focused(cx).unwrap())
    });
    window.simulate_input("Keep the unsent draft");
    window.update(|window, cx| {
        shell.update(cx, |shell, cx| shell.open_settings(window, cx));
        window.draw(cx).clear(cx);
        assert!(shell.read(cx).active_seat_view(cx).is_none());
        assert!(shell.update(cx, |shell, cx| shell.return_from_settings(window, cx)));
        window.draw(cx).clear(cx);
        assert_eq!(shell.read(cx).active_seat_view(cx), Some(&view));
        assert_eq!(view.read(cx).target(), target);
        assert_eq!(window.focused(cx), Some(focus));
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item.value() == Some("Keep the unsent draft"))
        );
    });
}

#[gpui::test]
async fn lead_chat_shortcut_works_with_project_row_focused(cx: &mut gpui::TestAppContext) {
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
    let (shell, window, _shell_root) = mount_roster_shell(cx).await;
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
    window.update(|_, cx| {
        assert_eq!(
            shell
                .read(cx)
                .active_seat_view(cx)
                .map(|view| view.read(cx).target()),
            Some(target)
        );
    });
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
async fn keyboard_collapse_from_sidebar_row_moves_focus_to_rail_not_composer(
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
    let (shell, window, _shell_root) = mount_roster_shell(cx).await;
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
async fn enter_on_sidebar_toggle_does_not_open_a_roster_seat(cx: &mut gpui::TestAppContext) {
    let (_app_root, shell, mut window) = full_shell_window(cx).await;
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
    let (_app_root, _host_root, mut host, shell, mut window) =
        full_shell_with_test_host(test_cx).await;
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
async fn enter_still_selects_roster_outside_settings(test_cx: &mut gpui::TestAppContext) {
    let (_app_root, shell, mut window) = full_shell_window(test_cx).await;
    window.update(|window, cx| {
        shell.update(cx, |shell, cx| {
            assert!(!shell.snapshot.seats.is_empty());
            shell.destination = AppDestination::ProjectHome;
            shell.selected_index = None;
            shell.rail_index = 0;
            shell.ui.roster.wide_focus_target = Some(WideFocusTarget::Roster);
            shell.focus_handle.focus(window, cx);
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
async fn retained_project_files_click_does_not_open_for_replacement_seat(
    cx: &mut gpui::TestAppContext,
) {
    use gpui::InputEvent as _;

    let (_app_root, shell, mut window) = full_shell_window(cx).await;
    let root = tempfile::tempdir().unwrap();
    let executor = tokio::runtime::Runtime::new().unwrap();
    let (runtime, data, seat) = seat_fixture(root.path(), &executor);
    let replacement_id = hull_core::SeatId::new();
    executor
        .block_on(runtime.create_seat(
            seat.project,
            replacement_id,
            "Builder".into(),
            "builder".into(),
        ))
        .unwrap();
    let replacement = executor
        .block_on(runtime.seat_view_snapshot(seat.project, 20))
        .unwrap()
        .seats
        .into_iter()
        .find(|seat| seat.seat == replacement_id)
        .unwrap();
    let position = window.update(|window, cx| {
        shell.update(cx, |shell, cx| {
            mount_seat_project(shell, data, seat, window, cx);
            shell.snapshot.seats.push(replacement);
            shell.selected_index = Some(0);
            shell.set_destination(AppDestination::Seats, cx);
            shell.sync_seat_view(window, cx);
        });
        window.draw(cx).clear(cx);
        let position = gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|item| item.visible() && item.label() == Some("Browse project files"))
            .expect("mounted Browse project files")
            .bounds()
            .center();
        window.dispatch_event(
            MouseDownEvent {
                position,
                modifiers: Modifiers::default(),
                button: MouseButton::Left,
                click_count: 1,
                first_mouse: false,
            }
            .to_platform_input(),
            cx,
        );
        shell.update(cx, |shell, cx| {
            shell.selected_index = Some(1);
            shell.sync_seat_view(window, cx);
        });
        let focus = window.focused(cx);
        window.dispatch_event(
            MouseUpEvent {
                position,
                modifiers: Modifiers::default(),
                button: MouseButton::Left,
                click_count: 1,
            }
            .to_platform_input(),
            cx,
        );
        let view = shell.read(cx).active_seat_view(cx).unwrap().read(cx);
        assert_eq!(view.target().seat, replacement_id);
        assert!(
            !view.file_browser_visible(),
            "old click must not open files for the new seat"
        );
        assert_eq!(window.focused(cx), focus, "old click must not move focus");
        window.draw(cx).clear(cx);
        position
    });
    window.simulate_click(position, Modifiers::default());
    window.update(|_, cx| {
        assert!(
            shell
                .read(cx)
                .active_seat_view(cx)
                .unwrap()
                .read(cx)
                .file_browser_visible()
        );
    });
    executor
        .block_on(runtime.shutdown(hull_runtime::ShutdownMode::Drain))
        .unwrap();
}

#[gpui::test]
async fn closing_project_file_browser_returns_keyboard_focus_to_folder(
    cx: &mut gpui::TestAppContext,
) {
    let (_app_root, shell, mut window) = full_shell_window(cx).await;
    let root = tempfile::tempdir().unwrap();
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let (runtime, data, seat) = seat_fixture(root.path(), &executor);
    let folder = window.update(|window, cx| {
        shell.update(cx, |shell, cx| {
            mount_seat_project(shell, data, seat, window, cx);
            shell.selected_index = Some(0);
            shell.set_destination(AppDestination::Seats, cx);
            shell.sync_seat_view(window, cx);
            shell.project_files_focus.clone()
        })
    });
    let folder_visible = |window: &mut gpui::VisualTestContext| {
        window.update(|window, cx| {
            window.draw(cx).clear(cx);
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item.visible() && item.label() == Some("Browse project files"))
        })
    };
    for width in [1280., 760.] {
        window.simulate_resize(size(px(width), px(800.)));
        assert!(folder_visible(&mut window));
        window.update(|window, cx| folder.focus(window, cx));
        press_offscreen_key(&mut window, "enter");
        assert!(!folder_visible(&mut window));
        press_offscreen_key(&mut window, "escape");
        for _ in 0..2 {
            window.update(|window, cx| {
                window.simulate_next_frame(cx);
                window.draw(cx).clear(cx);
            });
        }
        assert!(folder_visible(&mut window));
        window.update(|window, _| assert!(folder.is_focused(window)));
    }
    executor
        .block_on(runtime.shutdown(hull_runtime::ShutdownMode::Drain))
        .unwrap();
}

#[gpui::test]
async fn sidebar_toggle_exposes_accessible_name_and_shortcut_tooltip(
    cx: &mut gpui::TestAppContext,
) {
    cx.update(|cx| {
        crate::theme::init_test_app(cx);
        cx.set_global(KeymapState::default());
    });
    let (shell, window, _shell_root) = mount_roster_shell(cx).await;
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
async fn shortcut_moves_sidebar_focus_to_the_collapsed_rail(cx: &mut gpui::TestAppContext) {
    cx.update(|cx| {
        crate::theme::init_test_app(cx);
        cx.set_global(KeymapState::default());
    });
    let (shell, window, _shell_root) = mount_roster_shell(cx).await;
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
async fn shortcut_keeps_focus_on_the_project_switcher(cx: &mut gpui::TestAppContext) {
    cx.update(|cx| {
        crate::theme::init_test_app(cx);
        cx.set_global(KeymapState::default());
    });
    let (shell, window, _shell_root) = mount_roster_shell(cx).await;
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
    let collapsed = project_switcher_bounds(window)[0];
    assert_eq!(collapsed.size.width, px(TITLEBAR_SWITCHER_WIDTH));
    window.simulate_resize(size(px(960.), px(800.)));
    let wide = project_switcher_bounds(window)[0];
    assert_eq!(wide.size.width, px(TITLEBAR_SWITCHER_WIDTH));
    window.simulate_resize(size(px(959.), px(800.)));
    let narrow = project_switcher_bounds(window)[0];
    assert!(narrow.size.width < wide.size.width);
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
async fn retained_old_dismiss_does_not_close_reopened_dropdown(test_cx: &mut gpui::TestAppContext) {
    use gpui_component::{
        button::Button,
        menu::{DropdownMenu as _, PopupMenu, PopupMenuItem},
    };
    struct Root {
        menu: std::rc::Rc<std::cell::RefCell<Option<gpui::WeakEntity<PopupMenu>>>>,
    }
    impl gpui::Render for Root {
        fn render(
            &mut self,
            _: &mut gpui::Window,
            _: &mut gpui::Context<Self>,
        ) -> impl gpui::IntoElement {
            let slot = self.menu.clone();
            div().size_full().child(
                Button::new("dropdown-probe")
                    .label("Choose")
                    .w(px(100.))
                    .h(px(30.))
                    .dropdown_menu(move |menu, _, cx| {
                        *slot.borrow_mut() = Some(cx.weak_entity());
                        menu.item(PopupMenuItem::new("First"))
                    }),
            )
        }
    }
    test_cx.update(crate::theme::init_test_app);
    let menu = std::rc::Rc::new(std::cell::RefCell::new(None::<gpui::WeakEntity<PopupMenu>>));
    let capture = menu.clone();
    let (_, window) = test_cx.add_window_view(move |window, cx| {
        gpui_kit::base::Root::new(cx.new(|_| Root { menu: capture }), window, cx)
    });
    window.update(|window, cx| window.draw(cx).clear(cx));
    window.simulate_click(point(px(10.), px(10.)), Modifiers::default());
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
    });
    let old = menu
        .borrow()
        .as_ref()
        .and_then(gpui::WeakEntity::upgrade)
        .expect("first menu");
    window.simulate_click(point(px(10.), px(10.)), Modifiers::default());
    window.update(|window, cx| window.draw(cx).clear(cx));
    window.simulate_click(point(px(10.), px(10.)), Modifiers::default());
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
    });
    let new = menu
        .borrow()
        .as_ref()
        .and_then(gpui::WeakEntity::upgrade)
        .expect("reopened menu");
    assert_ne!(old.entity_id(), new.entity_id());
    let new_focus = window.update(|window, cx| window.focused(cx));
    window.update(|_, cx| old.update(cx, |_, cx| cx.emit(gpui::DismissEvent)));
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item.role() == Some(gpui::Role::Menu)),
            "old dismissal must not close reopened dropdown"
        );
        assert_eq!(
            window.focused(cx),
            new_focus,
            "old dismissal must preserve current focus"
        );
    });
    window.simulate_keystrokes("escape");
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert!(
            !gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item.role() == Some(gpui::Role::Menu)),
            "fresh Escape closes the current dropdown"
        );
    });
}

#[gpui::test]
async fn dropdown_matches_measured_trigger_width(test_cx: &mut gpui::TestAppContext) {
    use gpui_component::{
        button::Button,
        menu::{DropdownMenu as _, PopupMenuItem},
    };
    struct Root;
    impl gpui::Render for Root {
        fn render(
            &mut self,
            _: &mut gpui::Window,
            _: &mut gpui::Context<Self>,
        ) -> impl gpui::IntoElement {
            div().size_full().child(
                Button::new("width-trigger")
                    .label("Choose")
                    .w(px(240.))
                    .h(px(30.))
                    .dropdown_menu(|menu, _, _| menu.item(PopupMenuItem::new("First")))
                    .match_trigger_width(true),
            )
        }
    }
    test_cx.update(crate::theme::init_test_app);
    let (_, window) = test_cx
        .add_window_view(|window, cx| gpui_kit::base::Root::new(cx.new(|_| Root), window, cx));
    window.simulate_resize(size(px(760.), px(480.)));
    window.update(|window, cx| window.draw(cx).clear(cx));
    window.simulate_click(point(px(10.), px(10.)), Modifiers::default());
    window.update(|window, cx| {
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        let menu = snapshots
            .iter()
            .find(|item| item.role() == Some(gpui::Role::Menu))
            .expect("open menu");
        assert_eq!(menu.bounds().size.width, px(240.));
    });
}

#[gpui::test]
async fn dropdown_reflows_with_a_full_width_trigger(test_cx: &mut gpui::TestAppContext) {
    use gpui_component::{
        button::Button,
        menu::{DropdownMenu as _, PopupMenuItem},
    };
    struct Root {
        width: f32,
    }
    impl gpui::Render for Root {
        fn render(
            &mut self,
            _: &mut gpui::Window,
            _: &mut gpui::Context<Self>,
        ) -> impl gpui::IntoElement {
            div().size_full().child(
                div().w(px(self.width)).child(
                    Button::new("width-trigger")
                        .label("Choose")
                        .w_full()
                        .h(px(30.))
                        .dropdown_menu(|menu, _, _| menu.item(PopupMenuItem::new("First")))
                        .match_trigger_width(true),
                ),
            )
        }
    }
    test_cx.update(crate::theme::init_test_app);
    let slot = std::rc::Rc::new(std::cell::RefCell::new(None));
    let capture = slot.clone();
    let (_, window) = test_cx.add_window_view(move |window, cx| {
        let root = cx.new(|_| Root { width: 240. });
        *capture.borrow_mut() = Some(root.clone());
        gpui_kit::base::Root::new(root, window, cx)
    });
    let root = slot.borrow().clone().unwrap();
    window.simulate_resize(size(px(760.), px(480.)));
    window.update(|window, cx| window.draw(cx).clear(cx));
    window.simulate_click(point(px(10.), px(10.)), Modifiers::default());
    let width = |window: &mut gpui::Window, cx: &mut gpui::App| {
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .iter()
            .find(|item| item.role() == Some(gpui::Role::Menu))
            .expect("open menu")
            .bounds()
            .size
            .width
    };
    window.update(|window, cx| assert_eq!(width(window, cx), px(240.)));
    window.update(|window, cx| {
        root.update(cx, |root, cx| {
            root.width = 320.;
            cx.notify();
        });
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
    });
    window.update(|window, cx| assert_eq!(width(window, cx), px(320.)));
}

#[gpui::test]
async fn project_actions_trigger_is_a_compact_square(test_cx: &mut gpui::TestAppContext) {
    test_cx.update(crate::theme::init_test_app);
    test_cx.update(|cx| cx.set_global(KeymapState::default()));
    let (shell, window, _root) = mount_roster_shell(test_cx).await;
    window.simulate_resize(size(px(1280.), px(800.)));
    window.update(|window, cx| {
        shell.update(cx, |shell, cx| {
            shell.sidebar = cx.new(|_| {
                Sidebar::new(vec![hull_core::ProjectListItem {
                    id: hull_core::ProjectId::new(),
                    name: "Scratch".into(),
                    root: std::env::temp_dir(),
                    created_at: hull_core::Timestamp::now(),
                    order: 0,
                    archived_at: None,
                }])
            });
            shell.sync_sidebar(cx);
            cx.notify();
        });
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        let action = snapshots
            .iter()
            .find(|item| item.label() == Some("Project actions"))
            .unwrap_or_else(|| {
                panic!(
                    "project actions; visible labels: {:?}",
                    snapshots
                        .iter()
                        .filter_map(|item| item.label())
                        .collect::<Vec<_>>()
                )
            });
        assert_eq!(
            action.bounds().size,
            size(
                px(crate::theme::CONTROL_HEIGHT_SM),
                px(crate::theme::CONTROL_HEIGHT_SM)
            )
        );
    });
}

#[gpui::test]
fn fixed_width_popup_fits_a_narrow_viewport(cx: &mut gpui::TestAppContext) {
    use gpui_kit::TestSupportExt as _;
    struct Root;
    impl gpui::Render for Root {
        fn render(
            &mut self,
            _: &mut gpui::Window,
            _: &mut gpui::Context<Self>,
        ) -> impl gpui::IntoElement {
            div().size_full().child(
                gpui_kit::base::Popup::new("wide-popup", div().size(px(24.)))
                    .constrain_height(true)
                    .content(
                        div()
                            .id("wide-popup-content")
                            .w(px(280.))
                            .max_w_full()
                            .h(px(28.))
                            .role(gpui::Role::Menu)
                            .aria_label("Wide popup")
                            .test_support(),
                    ),
            )
        }
    }
    cx.update(crate::theme::init_test_app);
    let (_, window) =
        cx.add_window_view(|window, cx| gpui_kit::base::Root::new(cx.new(|_| Root), window, cx));
    window.simulate_resize(size(px(120.), px(240.)));
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        let menu = gpui_kit::base::test_support::snapshots(window)
            .iter()
            .find(|item| item.label() == Some("Wide popup"))
            .unwrap()
            .bounds();
        assert!(
            menu.left() >= px(0.) && menu.right() <= window.viewport_size().width,
            "popup fits narrow viewport: {menu:?}"
        );
    });
    window.simulate_resize(size(px(760.), px(480.)));
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        let menu = gpui_kit::base::test_support::snapshots(window)
            .iter()
            .find(|item| item.label() == Some("Wide popup"))
            .unwrap()
            .bounds();
        assert_eq!(
            menu.size.width,
            px(280.),
            "normal popup keeps its preferred width"
        );
    });
}

#[gpui::test]
async fn fixed_width_dropdown_fits_a_narrow_viewport(cx: &mut gpui::TestAppContext) {
    use gpui_component::{
        button::Button,
        menu::{DropdownMenu as _, PopupMenuItem},
    };
    struct Root(std::rc::Rc<std::cell::Cell<bool>>);
    impl gpui::Render for Root {
        fn render(
            &mut self,
            _: &mut gpui::Window,
            _: &mut gpui::Context<Self>,
        ) -> impl gpui::IntoElement {
            let activated = self.0.clone();
            div()
                .size_full()
                .child(Button::new("narrow-trigger").label("Choose").dropdown_menu(
                    move |menu, _, _| {
                        let activated = activated.clone();
                        menu.min_w(px(200.))
                            .max_w(px(200.))
                            .check_side(gpui_component::Side::Right)
                            .item(
                                PopupMenuItem::new("Selected")
                                    .checked(true)
                                    .on_click(move |_, _, _| activated.set(true)),
                            )
                    },
                ))
        }
    }
    cx.update(crate::theme::init_test_app);
    let activated = std::rc::Rc::new(std::cell::Cell::new(false));
    let capture = activated.clone();
    let (_, window) = cx.add_window_view(move |window, cx| {
        gpui_kit::base::Root::new(cx.new(|_| Root(capture)), window, cx)
    });
    window.simulate_resize(size(px(120.), px(240.)));
    window.update(|window, cx| window.draw(cx).clear(cx));
    window.simulate_click(point(px(20.), px(15.)), Modifiers::default());
    let item = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        let menu = snapshots
            .iter()
            .find(|item| item.role() == Some(gpui::Role::Menu))
            .expect("menu")
            .bounds();
        assert!(
            menu.left() >= px(0.) && menu.right() <= window.viewport_size().width,
            "fixed menu must fit narrow viewport: {menu:?}"
        );
        let item = snapshots
            .iter()
            .find(|item| item.label() == Some("Selected"))
            .unwrap();
        assert_eq!(item.checked(), Some(true));
        assert!(
            item.bounds().left() >= menu.left() && item.bounds().right() <= menu.right(),
            "checked row must fit within its menu"
        );
        item.bounds().center()
    });
    window.simulate_click(item, Modifiers::default());
    assert!(activated.get(), "visible checked row remains actionable");
    window.simulate_resize(size(px(760.), px(480.)));
    window.update(|window, cx| window.draw(cx).clear(cx));
    window.simulate_click(point(px(20.), px(15.)), Modifiers::default());
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        let menu = gpui_kit::base::test_support::snapshots(window)
            .iter()
            .find(|item| item.role() == Some(gpui::Role::Menu))
            .unwrap()
            .bounds();
        assert_eq!(
            menu.size.width,
            px(200.),
            "normal menu keeps its intended width"
        );
    });
}

#[gpui::test]
async fn dropdown_keyboard_skips_disabled_first_item(cx: &mut gpui::TestAppContext) {
    use gpui_component::{
        button::Button,
        menu::{DropdownMenu as _, PopupMenuItem},
    };
    struct Root(std::rc::Rc<std::cell::Cell<usize>>);
    impl gpui::Render for Root {
        fn render(
            &mut self,
            _: &mut gpui::Window,
            _: &mut gpui::Context<Self>,
        ) -> impl gpui::IntoElement {
            let hits = self.0.clone();
            div().size_full().child(
                Button::new("disabled-first-trigger")
                    .label("Choose")
                    .dropdown_menu(move |menu, _, _| {
                        let disabled_hits = hits.clone();
                        let enabled_hits = hits.clone();
                        menu.item(
                            PopupMenuItem::new("Unavailable")
                                .disabled(true)
                                .on_click(move |_, _, _| disabled_hits.set(1)),
                        )
                        .item(
                            PopupMenuItem::new("Available")
                                .on_click(move |_, _, _| enabled_hits.set(2)),
                        )
                    }),
            )
        }
    }
    cx.update(crate::theme::init_test_app);
    let hits = std::rc::Rc::new(std::cell::Cell::new(0));
    let capture = hits.clone();
    let (_, window) = cx.add_window_view(move |window, cx| {
        gpui_kit::base::Root::new(cx.new(|_| Root(capture)), window, cx)
    });
    window.update(|window, cx| window.draw(cx).clear(cx));
    window.simulate_click(point(px(20.), px(15.)), Modifiers::default());
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
    });
    window.simulate_keystrokes("down enter");
    window.update(|_, _| assert_eq!(hits.get(), 2, "initial Down skips disabled"));
    hits.set(0);
    window.simulate_click(point(px(20.), px(15.)), Modifiers::default());
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
    });
    window.simulate_keystrokes("down down enter");
    window.update(|_, _| assert_eq!(hits.get(), 2, "wrapping Down skips disabled"));
}

#[gpui::test]
async fn long_dropdown_stays_on_one_side_and_scrolls(test_cx: &mut gpui::TestAppContext) {
    use gpui_component::{
        button::Button,
        menu::{DropdownMenu as _, PopupMenuItem},
    };
    struct Root;
    impl gpui::Render for Root {
        fn render(
            &mut self,
            _: &mut gpui::Window,
            _: &mut gpui::Context<Self>,
        ) -> impl gpui::IntoElement {
            div().size_full().child(
                div().pt(px(180.)).child(
                    Button::new("long-trigger")
                        .label("Choose")
                        .w(px(150.))
                        .dropdown_menu(|menu, _, _| {
                            (0..30).fold(menu, |menu, index| {
                                menu.item(PopupMenuItem::new(format!("Option {index:02}")))
                            })
                        }),
                ),
            )
        }
    }
    test_cx.update(crate::theme::init_test_app);
    let (_, window) = test_cx
        .add_window_view(|window, cx| gpui_kit::base::Root::new(cx.new(|_| Root), window, cx));
    window.simulate_resize(size(px(760.), px(480.)));
    window.update(|window, cx| window.draw(cx).clear(cx));
    window.simulate_click(point(px(20.), px(190.)), Modifiers::default());
    window.update(|window, cx| {
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        let menu = snapshots
            .iter()
            .find(|item| item.role() == Some(gpui::Role::Menu))
            .expect("menu")
            .bounds();
        let trigger = snapshots
            .iter()
            .find(|item| item.label() == Some("Choose"))
            .expect("trigger")
            .bounds();
        assert!(
            menu.bottom() <= trigger.top() || menu.top() >= trigger.bottom(),
            "menu must not cover its trigger: {menu:?} {trigger:?}"
        );
    });
    let menu = window.update(|window, _| {
        gpui_kit::base::test_support::snapshots(window)
            .iter()
            .find(|item| item.role() == Some(gpui::Role::Menu))
            .unwrap()
            .bounds()
    });
    window.simulate_event(gpui::ScrollWheelEvent {
        position: menu.center(),
        delta: gpui::ScrollDelta::Pixels(point(px(0.), px(-3000.))),
        ..Default::default()
    });
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        let last = snapshots
            .iter()
            .find(|item| item.label() == Some("Option 29"))
            .expect("last option");
        assert!(
            last.bounds().top() >= menu.top() && last.bounds().bottom() <= menu.bottom(),
            "last item must be reachable"
        );
    });
}

#[gpui::test]
async fn long_dropdown_rebounds_when_trigger_moves(test_cx: &mut gpui::TestAppContext) {
    use gpui_component::{
        button::Button,
        menu::{DropdownMenu as _, PopupMenuItem},
    };
    struct Root {
        top: f32,
    }
    impl gpui::Render for Root {
        fn render(
            &mut self,
            _: &mut gpui::Window,
            _: &mut gpui::Context<Self>,
        ) -> impl gpui::IntoElement {
            div().size_full().child(
                div().pt(px(self.top)).child(
                    Button::new("moving-trigger")
                        .label("Choose")
                        .w(px(150.))
                        .dropdown_menu(|menu, _, _| {
                            (0..30).fold(menu, |menu, index| {
                                menu.item(PopupMenuItem::new(format!("Option {index:02}")))
                            })
                        }),
                ),
            )
        }
    }
    test_cx.update(crate::theme::init_test_app);
    let slot = std::rc::Rc::new(std::cell::RefCell::new(None));
    let capture = slot.clone();
    let (_, window) = test_cx.add_window_view(move |window, cx| {
        let root = cx.new(|_| Root { top: 20. });
        *capture.borrow_mut() = Some(root.clone());
        gpui_kit::base::Root::new(root, window, cx)
    });
    let root = slot.borrow().clone().unwrap();
    window.simulate_resize(size(px(760.), px(480.)));
    window.update(|window, cx| window.draw(cx).clear(cx));
    window.simulate_click(point(px(20.), px(30.)), Modifiers::default());
    window.update(|window, cx| {
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        root.update(cx, |root, cx| {
            root.top = 220.;
            cx.notify();
        });
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        let menu = snapshots
            .iter()
            .find(|item| item.role() == Some(gpui::Role::Menu))
            .expect("open menu")
            .bounds();
        let trigger = snapshots
            .iter()
            .find(|item| item.label() == Some("Choose"))
            .expect("trigger")
            .bounds();
        assert!(
            menu.bottom() <= trigger.top() || menu.top() >= trigger.bottom(),
            "moved menu overlaps its trigger: {menu:?} {trigger:?}"
        );
    });
}

#[gpui::test]
fn repeated_unkeyed_context_rows_do_not_dismiss_the_owner(cx: &mut gpui::TestAppContext) {
    use gpui_component::menu::{ContextMenuExt as _, PopupMenuItem};
    struct Root;
    impl gpui::Render for Root {
        fn render(
            &mut self,
            _: &mut gpui::Window,
            _: &mut gpui::Context<Self>,
        ) -> impl gpui::IntoElement {
            div().flex().flex_col().children((0..3).map(|_| {
                div()
                    .w(px(200.))
                    .h(px(40.))
                    .context_menu(|menu, _, _| menu.item(PopupMenuItem::new("Inspect")))
            }))
        }
    }
    cx.update(crate::theme::init_test_app);
    let (_, window) =
        cx.add_window_view(|window, cx| gpui_kit::base::Root::new(cx.new(|_| Root), window, cx));
    window.update(|window, cx| window.draw(cx).clear(cx));
    let press = point(px(20.), px(60.));
    window.simulate_mouse_down(press, MouseButton::Right, Modifiers::default());
    window.simulate_mouse_up(press, MouseButton::Right, Modifiers::default());
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item.label() == Some("Inspect")),
            "other unkeyed rows must not close the owner"
        );
    });
}

#[gpui::test]
async fn context_menu_near_edge_stays_reachable_and_activates_once(cx: &mut gpui::TestAppContext) {
    use gpui_component::menu::{ContextMenuExt as _, PopupMenuItem};
    let hits = std::rc::Rc::new(std::cell::Cell::new(0));
    struct Root(std::rc::Rc<std::cell::Cell<usize>>);
    impl gpui::Render for Root {
        fn render(
            &mut self,
            _: &mut gpui::Window,
            _: &mut gpui::Context<Self>,
        ) -> impl gpui::IntoElement {
            let hits = self.0.clone();
            div()
                .id("context-target")
                .size_full()
                .context_menu(move |menu, _, _| {
                    let hits = hits.clone();
                    menu.item(
                        PopupMenuItem::new("Inspect")
                            .on_click(move |_, _, _| hits.set(hits.get() + 1)),
                    )
                })
        }
    }
    cx.update(crate::theme::init_test_app);
    let capture = hits.clone();
    let (_, window) = cx.add_window_view(move |window, cx| {
        gpui_kit::base::Root::new(cx.new(|_| Root(capture)), window, cx)
    });
    window.simulate_resize(size(px(400.), px(300.)));
    window.update(|window, cx| window.draw(cx).clear(cx));
    let press = point(px(390.), px(290.));
    window.simulate_mouse_down(press, MouseButton::Right, Modifiers::default());
    window.simulate_mouse_up(press, MouseButton::Right, Modifiers::default());
    let item = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        let item = snapshots
            .iter()
            .find(|item| item.label() == Some("Inspect"))
            .expect("context menu item")
            .bounds();
        assert!(
            item.left() >= px(0.)
                && item.top() >= px(0.)
                && item.right() <= window.viewport_size().width
                && item.bottom() <= window.viewport_size().height,
            "context item fits: {item:?}"
        );
        item
    });
    window.simulate_click(item.center(), Modifiers::default());
    window.update(|_, _| assert_eq!(hits.get(), 1));
}

#[gpui::test]
async fn context_menu_keeps_more_than_half_the_viewport_when_it_fits(
    cx: &mut gpui::TestAppContext,
) {
    use gpui_component::menu::{ContextMenuExt as _, PopupMenuItem};
    struct Root;
    impl gpui::Render for Root {
        fn render(
            &mut self,
            _: &mut gpui::Window,
            _: &mut gpui::Context<Self>,
        ) -> impl gpui::IntoElement {
            div()
                .id("context-fit-target")
                .size_full()
                .context_menu(|menu, _, _| {
                    (0..10).fold(menu, |menu, index| {
                        menu.item(PopupMenuItem::new(format!("Option {index:02}")))
                    })
                })
        }
    }
    cx.update(crate::theme::init_test_app);
    let (_, window) =
        cx.add_window_view(|window, cx| gpui_kit::base::Root::new(cx.new(|_| Root), window, cx));
    window.simulate_resize(size(px(400.), px(400.)));
    window.update(|window, cx| window.draw(cx).clear(cx));
    let press = point(px(12.), px(12.));
    window.simulate_mouse_down(press, MouseButton::Right, Modifiers::default());
    window.simulate_mouse_up(press, MouseButton::Right, Modifiers::default());
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        let menu = snapshots
            .iter()
            .find(|item| item.role() == Some(gpui::Role::Menu))
            .expect("menu")
            .bounds();
        let last = snapshots
            .iter()
            .find(|item| item.label() == Some("Option 09"))
            .expect("last action")
            .bounds();
        assert!(
            menu.size.height > window.viewport_size().height / 2.,
            "fitting menu must not be clipped at half the window"
        );
        assert!(
            last.bottom() <= menu.bottom() && menu.bottom() <= window.viewport_size().height,
            "last action must fit without scroll"
        );
    });
}

#[gpui::test]
async fn long_context_menu_scrolls_to_last_action_in_short_window(cx: &mut gpui::TestAppContext) {
    use gpui_component::menu::{ContextMenuExt as _, PopupMenuItem};
    let hits = std::rc::Rc::new(std::cell::Cell::new(0));
    struct Root(std::rc::Rc<std::cell::Cell<usize>>);
    impl gpui::Render for Root {
        fn render(
            &mut self,
            _: &mut gpui::Window,
            _: &mut gpui::Context<Self>,
        ) -> impl gpui::IntoElement {
            let hits = self.0.clone();
            div()
                .id("long-context-target")
                .size_full()
                .context_menu(move |menu, _, _| {
                    (0..20).fold(menu, |menu, index| {
                        let hits = hits.clone();
                        menu.item(
                            PopupMenuItem::new(format!("Option {index:02}"))
                                .on_click(move |_, _, _| hits.set(index + 1)),
                        )
                    })
                })
        }
    }
    cx.update(crate::theme::init_test_app);
    let capture = hits.clone();
    let (_, window) = cx.add_window_view(move |window, cx| {
        gpui_kit::base::Root::new(cx.new(|_| Root(capture)), window, cx)
    });
    window.simulate_resize(size(px(400.), px(160.)));
    window.update(|window, cx| window.draw(cx).clear(cx));
    let press = point(px(100.), px(60.));
    window.simulate_mouse_down(press, MouseButton::Right, Modifiers::default());
    window.simulate_mouse_up(press, MouseButton::Right, Modifiers::default());
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
    });
    window.simulate_resize(size(px(400.), px(100.)));
    let menu = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        let menu = gpui_kit::base::test_support::snapshots(window)
            .iter()
            .find(|item| item.role() == Some(gpui::Role::Menu))
            .expect("context menu")
            .bounds();
        assert!(
            menu.top() >= px(0.) && menu.bottom() <= window.viewport_size().height,
            "open menu must fit after resize: {menu:?}"
        );
        menu
    });
    window.update(|window, _| {
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        let last = snapshots
            .iter()
            .find(|item| item.label() == Some("Option 19"))
            .expect("last action")
            .bounds();
        assert!(last.bottom() > menu.bottom(), "last action starts clipped");
    });
    for _ in 0..20 {
        window.simulate_keystrokes("down");
    }
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        let last = snapshots
            .iter()
            .find(|item| item.label() == Some("Option 19"))
            .expect("last action")
            .bounds();
        assert!(
            last.top() >= menu.top() && last.bottom() <= menu.bottom(),
            "keyboard reveals last action"
        );
    });
    window.simulate_keystrokes("enter");
    window.update(|_, _| assert_eq!(hits.get(), 20));
    hits.set(0);
    let press = point(px(100.), px(60.));
    window.simulate_mouse_down(press, MouseButton::Right, Modifiers::default());
    window.simulate_mouse_up(press, MouseButton::Right, Modifiers::default());
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
    });
    window.simulate_event(gpui::ScrollWheelEvent {
        position: menu.center(),
        delta: gpui::ScrollDelta::Pixels(point(px(0.), px(-3000.))),
        ..Default::default()
    });
    let last = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        let last = snapshots
            .iter()
            .find(|item| item.label() == Some("Option 19"))
            .expect("last action")
            .bounds();
        assert!(
            last.top() >= menu.top() && last.bottom() <= menu.bottom(),
            "last action reachable within menu: {last:?}, {menu:?}"
        );
        last
    });
    window.simulate_click(last.center(), Modifiers::default());
    window.update(|_, _| assert_eq!(hits.get(), 20));
}

#[gpui::test]
async fn submenu_keyboard_entry_skips_disabled_first_item(cx: &mut gpui::TestAppContext) {
    use gpui_component::menu::{ContextMenuExt as _, PopupMenuItem};
    struct Root(std::rc::Rc<std::cell::Cell<usize>>);
    impl gpui::Render for Root {
        fn render(
            &mut self,
            _: &mut gpui::Window,
            _: &mut gpui::Context<Self>,
        ) -> impl gpui::IntoElement {
            let hits = self.0.clone();
            div()
                .id("submenu-target")
                .size_full()
                .context_menu(move |menu, window, cx| {
                    let hits = hits.clone();
                    menu.submenu("More", window, cx, move |menu, _, _| {
                        let disabled_hits = hits.clone();
                        let enabled_hits = hits.clone();
                        menu.item(
                            PopupMenuItem::new("Unavailable")
                                .disabled(true)
                                .on_click(move |_, _, _| disabled_hits.set(1)),
                        )
                        .item(
                            PopupMenuItem::new("Available")
                                .on_click(move |_, _, _| enabled_hits.set(2)),
                        )
                    })
                })
        }
    }
    cx.update(crate::theme::init_test_app);
    let hits = std::rc::Rc::new(std::cell::Cell::new(0));
    let capture = hits.clone();
    let (_, window) = cx.add_window_view(move |window, cx| {
        gpui_kit::base::Root::new(cx.new(|_| Root(capture)), window, cx)
    });
    window.update(|window, cx| window.draw(cx).clear(cx));
    let press = point(px(100.), px(60.));
    window.simulate_mouse_down(press, MouseButton::Right, Modifiers::default());
    window.simulate_mouse_up(press, MouseButton::Right, Modifiers::default());
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
    });
    window.simulate_keystrokes("down right");
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
    });
    window.simulate_keystrokes("enter");
    window.update(|_, _| assert_eq!(hits.get(), 2));
}

#[gpui::test]
async fn disabled_submenu_does_not_open_on_hover_or_keyboard(cx: &mut gpui::TestAppContext) {
    use gpui_component::menu::{ContextMenuExt as _, PopupMenu, PopupMenuItem};
    struct Root;
    impl gpui::Render for Root {
        fn render(
            &mut self,
            _: &mut gpui::Window,
            _: &mut gpui::Context<Self>,
        ) -> impl gpui::IntoElement {
            div()
                .id("disabled-submenu-target")
                .size_full()
                .context_menu(|menu, window, cx| {
                    let child = PopupMenu::build(window, cx, |menu, _, _| {
                        menu.item(PopupMenuItem::new("Hidden child"))
                    });
                    menu.item(PopupMenuItem::submenu("Unavailable submenu", child).disabled(true))
                        .item(PopupMenuItem::new("Available"))
                })
        }
    }
    cx.update(crate::theme::init_test_app);
    let (_, window) = cx
        .add_window_view(move |window, cx| gpui_kit::base::Root::new(cx.new(|_| Root), window, cx));
    window.update(|window, cx| window.draw(cx).clear(cx));
    let press = point(px(100.), px(60.));
    window.simulate_mouse_down(press, MouseButton::Right, Modifiers::default());
    window.simulate_mouse_up(press, MouseButton::Right, Modifiers::default());
    let disabled = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .iter()
            .find(|item| item.label() == Some("Unavailable submenu"))
            .unwrap()
            .bounds()
            .center()
    });
    window.simulate_mouse_move(disabled, None, Modifiers::default());
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        assert!(
            !gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item.label() == Some("Hidden child"))
        );
    });
    window.simulate_keystrokes("right");
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert!(
            !gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item.label() == Some("Hidden child"))
        );
    });
}

#[gpui::test]
async fn context_menu_dismisses_when_its_anchor_leaves_the_window(cx: &mut gpui::TestAppContext) {
    use gpui_component::menu::{ContextMenuExt as _, PopupMenuItem};
    struct Root(gpui::FocusHandle);
    impl gpui::Render for Root {
        fn render(
            &mut self,
            _: &mut gpui::Window,
            _: &mut gpui::Context<Self>,
        ) -> impl gpui::IntoElement {
            div()
                .id("resize-context-target")
                .size_full()
                .track_focus(&self.0)
                .context_menu(|menu, window, cx| {
                    menu.submenu("More", window, cx, |menu, _, _| {
                        menu.item(PopupMenuItem::new("Nested"))
                    })
                })
        }
    }
    cx.update(crate::theme::init_test_app);
    let root_slot = std::rc::Rc::new(std::cell::RefCell::new(None));
    let capture = root_slot.clone();
    let (_, window) = cx.add_window_view(move |window, cx| {
        let root = cx.new(|cx| Root(cx.focus_handle()));
        *capture.borrow_mut() = Some(root.clone());
        gpui_kit::base::Root::new(root, window, cx)
    });
    let root = root_slot.borrow().clone().unwrap();
    window.simulate_resize(size(px(400.), px(160.)));
    window.update(|window, cx| {
        let focus = root.read(cx).0.clone();
        focus.focus(window, cx);
        window.draw(cx).clear(cx);
    });
    let press = point(px(200.), px(150.));
    window.simulate_mouse_down(press, MouseButton::Right, Modifiers::default());
    window.simulate_mouse_up(press, MouseButton::Right, Modifiers::default());
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item.label() == Some("More"))
        );
    });
    window.simulate_keystrokes("down right");
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item.label() == Some("Nested")),
            "submenu opens before resize"
        );
    });
    window.simulate_resize(size(px(400.), px(100.)));
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
    });
    window.simulate_resize(size(px(400.), px(160.)));
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        assert!(
            !gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item.label() == Some("More") || item.label() == Some("Nested")),
            "dismissed menu must not return after expanding"
        );
        assert!(
            root.read(cx).0.is_focused(window),
            "focus returns to the trigger"
        );
    });
}

#[gpui::test]
async fn context_menu_resize_does_not_steal_external_focus(cx: &mut gpui::TestAppContext) {
    use gpui_component::menu::{ContextMenuExt as _, PopupMenuItem};
    struct Root {
        opener: gpui::FocusHandle,
        external: gpui::FocusHandle,
    }
    impl gpui::Render for Root {
        fn render(
            &mut self,
            _: &mut gpui::Window,
            _: &mut gpui::Context<Self>,
        ) -> impl gpui::IntoElement {
            div()
                .size_full()
                .child(
                    div()
                        .id("external-focus")
                        .track_focus(&self.external)
                        .h(px(20.)),
                )
                .child(
                    div()
                        .id("external-context")
                        .size_full()
                        .track_focus(&self.opener)
                        .context_menu(|menu, _, _| menu.item(PopupMenuItem::new("Inspect"))),
                )
        }
    }
    cx.update(crate::theme::init_test_app);
    let slot = std::rc::Rc::new(std::cell::RefCell::new(None));
    let capture = slot.clone();
    let (_, window) = cx.add_window_view(move |window, cx| {
        let root = cx.new(|cx| Root {
            opener: cx.focus_handle(),
            external: cx.focus_handle(),
        });
        *capture.borrow_mut() = Some(root.clone());
        gpui_kit::base::Root::new(root, window, cx)
    });
    let root = slot.borrow().clone().unwrap();
    window.simulate_resize(size(px(400.), px(160.)));
    window.update(|window, cx| {
        let focus = root.read(cx).opener.clone();
        focus.focus(window, cx);
        window.draw(cx).clear(cx);
    });
    let press = point(px(200.), px(150.));
    window.simulate_mouse_down(press, MouseButton::Right, Modifiers::default());
    window.simulate_mouse_up(press, MouseButton::Right, Modifiers::default());
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item.label() == Some("Inspect")),
            "menu must be open before focus moves"
        );
        let focus = root.read(cx).external.clone();
        focus.focus(window, cx);
        window.draw(cx).clear(cx);
    });
    window.simulate_resize(size(px(400.), px(100.)));
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        assert!(
            root.read(cx).external.is_focused(window),
            "dismissal must not steal external focus"
        );
    });
}

#[gpui::test]
async fn project_switcher_menu_fits_and_omits_appearance_choices(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.update(crate::theme::init_test_app);
    test_cx.update(|cx| {
        cx.bind_keys(crate::sidebar::switcher_bindings());
        cx.set_global(KeymapState::default());
    });
    let (shell, window, _shell_root) = mount_roster_shell(test_cx).await;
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
        assert_eq!(bounds.size.width, px(259.));
        assert!(bounds.origin.x >= px(0.));
        assert!(bounds.origin.x + bounds.size.width <= window_width);
    };

    let (menu_bounds, window_width) = open_menu(window);
    assert_fits(menu_bounds, window_width);
    window.update(|window, _cx| {
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        for label in ["Appearance", "System", "Light", "Dark", "Increase contrast"] {
            assert!(!snapshots.iter().any(|item| item.label() == Some(label)));
        }
    });
    window.simulate_keystrokes("escape");
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert!(shell.read(cx).sidebar_switcher_focus.is_focused(window));
    });
}

#[gpui::test]
async fn switcher_outside_dismiss_preserves_trigger_and_newer_focus(cx: &mut gpui::TestAppContext) {
    cx.update(crate::theme::init_test_app);
    cx.update(|cx| {
        cx.bind_keys(crate::sidebar::switcher_bindings());
        cx.set_global(KeymapState::default());
    });
    let (shell, window, _root) = mount_roster_shell(cx).await;
    window.simulate_resize(size(px(1200.), px(800.)));
    let open = |window: &mut gpui::VisualTestContext| {
        let trigger = project_switcher_bounds(window)[0];
        window.simulate_click(trigger.center(), Modifiers::default());
        window.update(|window, cx| {
            window.draw(cx).clear(cx);
            window.simulate_next_frame(cx);
            window.draw(cx).clear(cx);
        });
        let menu = window
            .debug_bounds("project-switcher-menu")
            .expect("menu opened");
        assert_eq!(menu.left(), trigger.left());
        assert_eq!(menu.size.width, trigger.size.width);
        trigger
    };
    let trigger = open(window);
    window.simulate_click(trigger.center(), Modifiers::default());
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
    });
    assert!(
        window.debug_bounds("project-switcher-menu").is_none(),
        "second trigger click closes rather than reopening"
    );
    open(window);
    window.update(|window, cx| {
        let focus = shell.read(cx).main_content_focus.clone();
        focus.focus(window, cx);
    });
    window.simulate_mouse_down(
        point(px(1180.), px(780.)),
        MouseButton::Left,
        Modifiers::default(),
    );
    window.simulate_mouse_up(
        point(px(1180.), px(780.)),
        MouseButton::Left,
        Modifiers::default(),
    );
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        assert!(
            shell.read(cx).main_content_focus.is_focused(window),
            "outside dismissal preserves newer focus"
        );
    });
    assert!(
        window.debug_bounds("project-switcher-menu").is_none(),
        "outside click closes menu"
    );
    open(window);
    window.simulate_keystrokes("escape");
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert!(
            shell.read(cx).sidebar_switcher_focus.is_focused(window),
            "Escape returns to switcher"
        );
    });
    assert!(
        window.debug_bounds("project-switcher-menu").is_none(),
        "Escape closes menu"
    );
}

#[gpui::test]
async fn settings_appearance_changes_apply_globally(test_cx: &mut gpui::TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    test_cx.update(crate::theme::init_test_app);
    test_cx.update(|cx| {
        cx.set_global(KeymapState::default());
        cx.set_global(crate::voice_preferences::VoicePreferences::load(Some(
            root.path(),
        )));
    });
    let (shell, window, _shell_root) = mount_roster_shell(test_cx).await;
    window.simulate_resize(size(px(1280.), px(800.)));
    window.update(|window, cx| {
        shell.update(cx, |shell, cx| shell.open_settings(window, cx));
        let settings = shell.read(cx).settings_view.clone().unwrap();
        settings.update(cx, |settings, cx| {
            settings.select_page(crate::settings_view::SettingsPage::Appearance, cx);
        });
        window.draw(cx).clear(cx);
    });
    let select = window.update(|window, _| {
        gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|item| item.label() == Some("System"))
            .expect("appearance select")
            .bounds()
    });
    window.simulate_click(select.center(), Modifiers::default());
    window.update(|window, cx| {
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
    });
    let dark = window.update(|window, _| {
        gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|item| item.label() == Some("Dark"))
            .expect("Dark option")
            .bounds()
    });
    window.simulate_click(dark.center(), Modifiers::default());
    let before = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert_eq!(
            shell.read(cx).ui.appearance_override,
            Some(gpui::WindowAppearance::Dark)
        );
        shell.read(cx).ui.increase_contrast
    });
    let contrast = window.update(|window, _| {
        gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|item| item.label() == Some("Increase contrast"))
            .expect("contrast switch")
            .bounds()
    });
    window.simulate_click(contrast.center(), Modifiers::default());
    window.update(|_, cx| assert_eq!(shell.read(cx).ui.increase_contrast, !before));
    assert_eq!(
        crate::voice_preferences::VoicePreferences::load(Some(root.path())).appearance,
        Some(gpui::WindowAppearance::Dark)
    );
}

#[gpui::test]
async fn project_switcher_keyboard_reveals_long_menu_without_activating(
    cx: &mut gpui::TestAppContext,
) {
    cx.executor().allow_parking();
    cx.update(|cx| {
        crate::theme::init_test_app(cx);
        cx.bind_keys(crate::sidebar::switcher_bindings());
        cx.set_global(KeymapState::default());
    });
    let root = tempfile::tempdir().unwrap();
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let (_runtime, data, seat) = switcher_projects_fixture(root.path(), &executor);
    let host = data.host_data();
    let (shell, window, _shell_root) = mount_roster_shell(cx).await;
    window.simulate_resize(size(px(760.), px(480.)));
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
    window.update(|window, cx| {
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
    });
    let menu = window.debug_bounds("project-switcher-menu").unwrap();
    assert_eq!(menu.size.width, px(259.), "normal switcher keeps its width");
    assert!(
        menu.size.height > px(480. * 0.8) && menu.bottom() <= px(480.),
        "long switcher should use the available side, not an arbitrary viewport fraction: {menu:?}"
    );
    window.simulate_resize(size(px(180.), px(480.)));
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
    });
    let narrow = window
        .debug_bounds("project-switcher-menu")
        .expect("switcher remains open");
    assert!(
        narrow.left() >= px(0.) && narrow.right() <= px(180.),
        "switcher fits narrow viewport: {narrow:?}"
    );
    window.update(|window, _| {
        let footer = gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|item| item.label() == Some("Quit Hull"))
            .unwrap()
            .bounds();
        assert!(
            footer.left() >= narrow.left()
                && footer.right() <= narrow.right()
                && footer.bottom() <= narrow.bottom(),
            "pinned footer fits the narrow menu: {footer:?}, {narrow:?}"
        );
    });
    window.simulate_resize(size(px(760.), px(480.)));
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
    });
    let quit_before = window.update(|window, _| {
        gpui_kit::base::test_support::snapshots(window)
            .iter()
            .find(|item| item.label() == Some("Quit Hull"))
            .expect("Quit action")
            .bounds()
    });
    scroll_switcher_to_bottom(window);
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let quit_after = gpui_kit::base::test_support::snapshots(window)
            .iter()
            .find(|item| item.label() == Some("Quit Hull"))
            .expect("Quit action after scrolling")
            .bounds();
        assert_eq!(
            quit_before, quit_after,
            "footer stays pinned when projects scroll"
        );
    });
    let mut quit_revealed = false;
    for _ in 0..PROJECT_PAGE_SIZE + 5 {
        window.simulate_keystrokes("down");
        let snapshots = window.update(|window, cx| {
            window.draw(cx).clear(cx);
            gpui_kit::base::test_support::snapshots(window)
        });
        let menu = window.debug_bounds("project-switcher-menu").unwrap();
        quit_revealed = snapshots.iter().any(|item| {
            item.label() == Some("Quit Hull")
                && item.bounds().top() >= menu.top()
                && item.bounds().bottom() <= menu.bottom()
        });
        if quit_revealed {
            break;
        }
    }
    assert!(
        quit_revealed,
        "keyboard navigation must reveal the last menu action"
    );
    assert!(
        window.debug_bounds("project-switcher-menu").is_some(),
        "navigation must not activate an item"
    );
}

#[gpui::test]
async fn project_archive_menu_focus_survives_row_reorder(cx: &mut gpui::TestAppContext) {
    cx.executor().allow_parking();
    cx.update(crate::theme::init_test_app);
    let (shell, window, root) = mount_roster_shell(cx).await;
    window.simulate_resize(size(px(1200.), px(480.)));
    let host = window.update(|_, cx| shell.read(cx).runtime_host.as_ref().unwrap().data());
    let runtime = host.runtime.clone();
    let executor = tokio::runtime::Runtime::new().unwrap();
    let target = hull_core::ProjectId::new();
    let mut previously_archived = Vec::new();
    for index in 0..14 {
        let project = if index == 10 {
            target
        } else {
            hull_core::ProjectId::new()
        };
        if index < 10 {
            previously_archived.push(project);
        }
        let name = if index == 10 {
            "Archive target".to_owned()
        } else {
            format!("Other {index:02}")
        };
        let path = root.path().join(format!("project-{index}"));
        std::fs::create_dir(&path).unwrap();
        executor
            .block_on(runtime.create_project(project, name, path))
            .unwrap();
    }
    for project in previously_archived {
        executor
            .block_on(runtime.archive_project(project, true))
            .unwrap();
    }
    let sidebar = window.update(|_, cx| shell.read(cx).sidebar.clone());
    window
        .real_condition(&sidebar, "scratch projects loaded", |sidebar, _| {
            sidebar.projects().len() >= 14
                && sidebar
                    .projects()
                    .iter()
                    .filter(|project| project.archived_at.is_some())
                    .count()
                    == 10
        })
        .await;
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.activate_window();
    });
    let row = window
        .debug_bounds("project-context-Archive target")
        .expect("project row");
    let press = row.center();
    window.simulate_mouse_down(press, MouseButton::Right, Modifiers::default());
    window.simulate_mouse_up(press, MouseButton::Right, Modifiers::default());
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item.label() == Some("Archive")),
            "project context menu open"
        );
    });
    window.simulate_keystrokes("down down down enter");
    window
        .real_condition(&sidebar, "target archived", |sidebar, _| {
            sidebar
                .projects()
                .iter()
                .any(|item| item.id == target && item.archived_at.is_some())
        })
        .await;
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        assert!(
            shell.read(cx).sidebar_toggle_focus.is_focused(window),
            "successful keyboard Archive moves focus to visible navigation"
        );
        assert!(
            !gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item.label() == Some("Archive")),
            "archive menu closes"
        );
    });
    window.update(|window, cx| {
        window.focus_next(cx);
        window.draw(cx).clear(cx);
        let items = gpui_kit::base::test_support::snapshots(window);
        assert!(
            items
                .iter()
                .any(|item| item.focused() == Some(true) && item.visible()),
            "Tab reaches a visible control after Archive, focused {:?}: {:?}",
            window.focused(cx),
            items
                .iter()
                .filter(|item| item.focused() == Some(true))
                .map(|item| (
                    item.label().map(str::to_owned),
                    item.visible(),
                    item.bounds()
                ))
                .collect::<Vec<_>>()
        );
    });
    window.simulate_event(gpui::ScrollWheelEvent {
        position: point(px(40.), px(250.)),
        delta: gpui::ScrollDelta::Pixels(point(px(0.), px(-3000.))),
        ..Default::default()
    });
    window.update(|window, cx| window.draw(cx).clear(cx));
    let archived_row = window
        .debug_bounds("project-context-Archive target")
        .expect("archived project row");
    window.simulate_mouse_down(
        archived_row.center(),
        MouseButton::Right,
        Modifiers::default(),
    );
    window.simulate_mouse_up(
        archived_row.center(),
        MouseButton::Right,
        Modifiers::default(),
    );
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item.label() == Some("Restore")),
            "restore menu opens"
        );
    });
    window.simulate_keystrokes("down down enter");
    window
        .real_condition(&sidebar, "target restored", |sidebar, _| {
            sidebar
                .projects()
                .iter()
                .any(|item| item.id == target && item.archived_at.is_none())
        })
        .await;
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        assert!(
            shell.read(cx).sidebar_toggle_focus.is_focused(window),
            "successful keyboard Restore keeps a visible focus owner"
        );
    });
}

#[gpui::test]
async fn restore_from_pointer_open_menu_respects_activation_modality(
    cx: &mut gpui::TestAppContext,
) {
    cx.executor().allow_parking();
    cx.update(crate::theme::init_test_app);
    let (shell, window, root) = mount_roster_shell(cx).await;
    window.simulate_resize(size(px(1280.), px(800.)));
    let (runtime, sidebar) = window.update(|_, cx| {
        let shell = shell.read(cx);
        (
            shell.runtime_host.as_ref().unwrap().data().runtime,
            shell.sidebar.clone(),
        )
    });
    let executor = tokio::runtime::Runtime::new().unwrap();
    let project = hull_core::ProjectId::new();
    let path = root.path().join("restore-focus-project");
    std::fs::create_dir(&path).unwrap();
    executor
        .block_on(runtime.create_project(project, "Restore focus".to_owned(), path))
        .unwrap();
    for keyboard in [false, true] {
        executor
            .block_on(runtime.archive_project(project, true))
            .unwrap();
        window
            .real_condition(&sidebar, "project archived", |sidebar, _| {
                sidebar
                    .projects()
                    .iter()
                    .any(|item| item.id == project && item.archived_at.is_some())
            })
            .await;
        window.update(|window, cx| {
            let prior_focus = shell.read(cx).sidebar_toggle_focus.clone();
            prior_focus.focus(window, cx);
            window.draw(cx).clear(cx);
        });
        let row = window
            .debug_bounds("project-context-Restore focus")
            .unwrap();
        let trigger = window.update(|window, _| {
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .find(|item| {
                    item.label() == Some("Project actions") && row.contains(&item.bounds().center())
                })
                .expect("archived project actions")
                .bounds()
                .center()
        });
        window.simulate_click(trigger, Modifiers::default());
        let restore = window.update(|window, cx| {
            window.simulate_next_frame(cx);
            window.draw(cx).clear(cx);
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .find(|item| item.label() == Some("Restore"))
                .expect("Restore menu item")
                .bounds()
                .center()
        });
        if keyboard {
            window.simulate_keystrokes("down down down down enter");
        } else {
            window.simulate_click(restore, Modifiers::default());
        }
        window
            .real_condition(&sidebar, "project restored", |sidebar, _| {
                sidebar
                    .projects()
                    .iter()
                    .any(|item| item.id == project && item.archived_at.is_none())
            })
            .await;
        window.update(|window, cx| {
            window.draw(cx).clear(cx);
            if keyboard {
                assert!(
                    gpui_kit::base::test_support::snapshots(window)
                        .iter()
                        .any(|item| {
                            item.label() == Some("Project actions")
                                && item.visible()
                                && item.focused() == Some(true)
                        }),
                    "keyboard Restore returns focus to the live opener"
                );
            } else {
                assert!(
                    shell.read(cx).sidebar_toggle_focus.is_focused(window),
                    "pointer-only Restore preserves the prior focus"
                );
            }
        });
    }
}

#[gpui::test]
async fn project_switcher_reveals_selected_project_on_open(cx: &mut gpui::TestAppContext) {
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
    let runtime = executor
        .block_on(hull_runtime::Runtime::open_local(root.path()))
        .unwrap();
    let current = hull_core::ProjectId::new();
    executor
        .block_on(runtime.create_project(
            current,
            "Z current".into(),
            root.path().canonicalize().unwrap(),
        ))
        .unwrap();
    for index in 0..24 {
        let name = format!("Project {index:02}");
        let directory = root.path().join(&name);
        std::fs::create_dir(&directory).unwrap();
        executor
            .block_on(runtime.create_project(hull_core::ProjectId::new(), name, directory))
            .unwrap();
    }
    let seat = hull_core::SeatId::new();
    executor
        .block_on(runtime.create_seat(current, seat, "Lead".into(), "lead".into()))
        .unwrap();
    let seat = executor
        .block_on(runtime.seat_view_snapshot(current, 20))
        .unwrap()
        .seats
        .into_iter()
        .find(|view| view.seat == seat)
        .unwrap();
    let data = crate::runtime_data::RuntimeProjectData::for_test_with_data_dir(
        runtime,
        executor.handle().clone(),
        current,
        "Z current",
        root.path().canonicalize().unwrap(),
    );
    let host = data.host_data();
    let (shell, window, _shell_root) = mount_roster_shell(cx).await;
    window.simulate_resize(size(px(760.), px(480.)));
    let sidebar = window.update(|window, cx| {
        shell.update(cx, |shell, cx| {
            mount_seat_project(shell, data, seat, window, cx)
        });
        let sidebar = shell.read(cx).sidebar.clone();
        sidebar.update(cx, |sidebar, cx| sidebar.reload(host, cx));
        sidebar
    });
    window
        .condition(&sidebar, |sidebar, _| sidebar.projects().len() == 25)
        .await;
    let switcher = project_switcher_bounds(window)[0];
    window.simulate_click(switcher.center(), Modifiers::default());
    window.update(|window, cx| {
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
    });
    let menu = window.debug_bounds("project-switcher-menu").unwrap();
    window.update(|window, _| {
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        let selected = snapshots
            .iter()
            .find(|item| {
                item.label() == Some("Z current") && item.role() == Some(gpui::Role::MenuItemRadio)
            })
            .expect("selected project");
        let footer = snapshots
            .iter()
            .find(|item| item.label() == Some("Add project…"))
            .expect("pinned footer");
        assert!(
            selected.bounds().top() >= menu.top()
                && selected.bounds().bottom() <= footer.bounds().top(),
            "selected project should be visible above the pinned footer"
        );
        assert_eq!(selected.checked(), Some(true));
    });
}

#[gpui::test]
async fn project_switcher_actions_remain_reachable_when_chrome_exceeds_side_room(
    cx: &mut gpui::TestAppContext,
) {
    cx.update(crate::theme::init_test_app);
    cx.update(|cx| {
        cx.bind_keys(crate::sidebar::switcher_bindings());
        cx.set_global(KeymapState::default());
    });
    let (_shell, window, _root) = mount_roster_shell(cx).await;
    window.simulate_resize(size(px(760.), px(80.)));
    let trigger = project_switcher_bounds(window)[0];
    window.simulate_click(trigger.center(), Modifiers::default());
    window.update(|window, cx| {
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        assert_eq!(
            window.viewport_size().height,
            px(80.),
            "test must exercise the small viewport"
        );
    });
    let menu = window
        .debug_bounds("project-switcher-menu")
        .expect("open switcher");
    window.update(|window, _| {
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        let quit = snapshots
            .iter()
            .find(|item| item.label() == Some("Quit Hull"))
            .expect("Quit action")
            .bounds();
        assert!(
            quit.bottom() > window.viewport_size().height,
            "Quit starts below the viewport: {quit:?}"
        );
    });
    window.simulate_keystrokes("down down down");
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        let quit = snapshots
            .iter()
            .find(|item| item.label() == Some("Quit Hull"))
            .expect("Quit action")
            .bounds();
        assert!(
            quit.top() >= px(0.) && quit.bottom() <= window.viewport_size().height,
            "keyboard navigation must reveal Quit: {quit:?}"
        );
    });
    window.simulate_event(gpui::ScrollWheelEvent {
        position: menu.center(),
        delta: gpui::ScrollDelta::Pixels(point(px(0.), px(1000.))),
        ..Default::default()
    });
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        let quit = snapshots
            .iter()
            .find(|item| item.label() == Some("Quit Hull"))
            .expect("Quit action")
            .bounds();
        assert!(
            quit.bottom() > window.viewport_size().height,
            "wheel scroll must persist without pointer movement: {quit:?}"
        );
    });
    window.simulate_keystrokes("up down");
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        let quit = snapshots
            .iter()
            .find(|item| item.label() == Some("Quit Hull"))
            .expect("Quit action")
            .bounds();
        assert!(
            quit.top() >= px(0.) && quit.bottom() <= window.viewport_size().height,
            "new keyboard navigation must reveal Quit: {quit:?}"
        );
    });
    window.simulate_resize(size(px(760.), px(480.)));
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
    });
    let normal_quit = window.update(|window, _| {
        gpui_kit::base::test_support::snapshots(window)
            .iter()
            .find(|item| item.label() == Some("Quit Hull"))
            .expect("Quit after resize")
            .bounds()
    });
    let normal_menu = window
        .debug_bounds("project-switcher-menu")
        .expect("normal switcher");
    window.simulate_event(gpui::ScrollWheelEvent {
        position: normal_menu.center(),
        delta: gpui::ScrollDelta::Pixels(point(px(0.), px(-1000.))),
        ..Default::default()
    });
    window.simulate_keystrokes("up down");
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        let quit = gpui_kit::base::test_support::snapshots(window)
            .iter()
            .find(|item| item.label() == Some("Quit Hull"))
            .expect("Quit after navigation")
            .bounds();
        assert_eq!(
            normal_quit, quit,
            "normal pinned footer must not follow stale fallback scroll"
        );
    });
    window.simulate_resize(size(px(760.), px(80.)));
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        let quit = gpui_kit::base::test_support::snapshots(window)
            .iter()
            .find(|item| item.label() == Some("Quit Hull"))
            .expect("Quit after shrinking")
            .bounds();
        assert!(
            quit.top() >= px(0.) && quit.bottom() <= window.viewport_size().height,
            "keyboard selection remains reachable after shrinking: {quit:?}"
        );
    });
}

#[gpui::test]
async fn keyboard_navigation_reaches_automatically_loaded_selected_project(
    cx: &mut gpui::TestAppContext,
) {
    cx.executor().allow_parking();
    cx.update(|cx| {
        crate::theme::init_test_app(cx);
        cx.bind_keys(crate::sidebar::switcher_bindings());
        cx.set_global(KeymapState::default());
    });
    let root = tempfile::tempdir().unwrap();
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let runtime = executor
        .block_on(hull_runtime::Runtime::open_local(root.path()))
        .unwrap();
    seed_switcher_projects(root.path(), &executor, &runtime);
    let page = executor
        .block_on(runtime.list_projects(PROJECT_PAGE_SIZE, 1))
        .unwrap();
    let project = page.projects.first().unwrap().id;
    let seat = hull_core::SeatId::new();
    executor
        .block_on(runtime.create_seat(project, seat, "Lead".into(), "lead".into()))
        .unwrap();
    let seat = executor
        .block_on(runtime.seat_view_snapshot(project, 20))
        .unwrap()
        .seats
        .into_iter()
        .find(|view| view.seat == seat)
        .unwrap();
    let data = crate::runtime_data::RuntimeProjectData::for_test_with_data_dir(
        runtime.clone(),
        executor.handle().clone(),
        project,
        "Beta project",
        root.path().canonicalize().unwrap(),
    );
    let host = data.host_data();
    let (shell, window, _shell_root) = mount_roster_shell(cx).await;
    window.simulate_resize(size(px(760.), px(480.)));
    let sidebar = window.update(|window, cx| {
        shell.update(cx, |shell, cx| {
            mount_seat_project(shell, data, seat, window, cx)
        });
        let sidebar = shell.read(cx).sidebar.clone();
        sidebar.update(cx, |sidebar, cx| sidebar.reload(host.clone(), cx));
        sidebar
    });
    window
        .condition(&sidebar, |sidebar, _| {
            sidebar.projects().len() == PROJECT_PAGE_SIZE
        })
        .await;
    let switcher = project_switcher_bounds(window)[0];
    window.simulate_click(switcher.center(), Modifiers::default());
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
    });
    let held = crate::runtime_data::test_support::occupy_host_read_slots(&host, window).await;
    window.simulate_keystrokes("up up up up");
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        let items = gpui_kit::base::test_support::snapshots(window);
        assert!(
            !items
                .iter()
                .any(|item| item.label() == Some("Load more projects")),
            "keyboard navigation requests the continuation without a Load more control"
        );
        assert!(
            items
                .iter()
                .any(|item| item.label() == Some("Add project…"))
        );
    });
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
    });
    window.simulate_resize(size(px(760.), px(380.)));
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
    });
    window.simulate_resize(size(px(760.), px(480.)));
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
    });
    drop(held);
    window
        .condition(&sidebar, |sidebar, _| {
            sidebar.projects().len() == PROJECT_PAGE_SIZE + 1
        })
        .await;
    window.simulate_keystrokes("down");
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        assert!(
            !snapshots
                .iter()
                .any(|item| item.label() == Some("Appearance"))
        );
        let selected = snapshots
            .iter()
            .find(|item| item.label() == Some("Beta project"))
            .expect("second page selected project");
        let footer = snapshots
            .iter()
            .find(|item| item.label() == Some("Add project…"))
            .expect("pinned footer");
        assert_eq!(
            selected.checked(),
            Some(true),
            "newly loaded project stays selected"
        );
        assert!(
            selected.bounds().top() >= px(0.)
                && selected.bounds().bottom() <= footer.bounds().top(),
            "selected project is revealed after page load: {:?}, footer {:?}",
            selected.bounds(),
            footer.bounds()
        );
    });
    window.simulate_keystrokes("down");
    window.update(|window, cx| {
        window.draw(cx).clear(cx); window.simulate_next_frame(cx); window.draw(cx).clear(cx);
        let items = gpui_kit::base::test_support::snapshots(window);
        let selected = items.iter().find(|item| item.label() == Some("Beta project")).expect("selected project");
        let footer = items.iter().find(|item| item.label() == Some("Add project…")).expect("pinned footer");
        assert!(selected.bounds().top() >= px(0.) && selected.bounds().bottom() <= footer.bounds().top(), "keyboard continues at page transition instead of jumping away from selected row: {:?}, {:?}", selected.bounds(), footer.bounds());
    });
    window.update(|_, cx| sidebar.update(cx, |sidebar, cx| sidebar.reload(host.clone(), cx)));
    window
        .condition(&sidebar, |sidebar, _| {
            sidebar.projects().len() == PROJECT_PAGE_SIZE
        })
        .await;
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
    });
    let held = crate::runtime_data::test_support::occupy_host_read_slots(&host, window).await;
    window.simulate_keystrokes("up up up up");
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
    });
    let list_point = window.update(|window, _| {
        gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|item| item.role() == Some(gpui::Role::MenuItemRadio) && item.visible())
            .expect("visible project")
            .bounds()
            .center()
    });
    window.simulate_event(gpui::ScrollWheelEvent {
        position: list_point,
        delta: gpui::ScrollDelta::Pixels(point(px(0.), px(20_000.))),
        ..Default::default()
    });
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
    });
    drop(held);
    window
        .condition(&sidebar, |sidebar, _| {
            sidebar.projects().len() == PROJECT_PAGE_SIZE + 1
        })
        .await;
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        let items = gpui_kit::base::test_support::snapshots(window);
        let first = items
            .iter()
            .find(|item| item.label() == Some("Project"))
            .expect("first project");
        let selected = items
            .iter()
            .find(|item| item.label() == Some("Beta project"))
            .expect("selected project");
        let footer = items
            .iter()
            .find(|item| item.label() == Some("Add project…"))
            .expect("pinned footer");
        assert!(
            first.visible()
                && first.bounds().top() >= px(0.)
                && first.bounds().bottom() <= footer.bounds().top(),
            "manual wheel position survives page completion: {:?}",
            first.bounds()
        );
        assert_eq!(
            selected.checked(),
            Some(true),
            "manual scrolling does not change the selection"
        );
    });
    executor
        .block_on(runtime.shutdown(hull_runtime::ShutdownMode::Drain))
        .unwrap();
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
    let (shell, window, _shell_root) = mount_roster_shell(cx).await;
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
    window
        .condition(&sidebar, |sidebar, _| {
            sidebar.projects().len() == PROJECT_PAGE_SIZE + 1
        })
        .await;
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        assert!(
            !snapshots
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
    let seed_runtime = executor
        .block_on(hull_runtime::Runtime::open_local(root.path()))
        .unwrap();
    let project = seed_switcher_projects(root.path(), &executor, &seed_runtime);
    executor
        .block_on(seed_runtime.shutdown(hull_runtime::ShutdownMode::Drain))
        .unwrap();
    drop(seed_runtime);
    let shell_path = super::startup_tests::controlled_shell(root.path(), "exec /bin/sh -c \"$3\"");
    let launch = super::startup_tests::scratch_launch(root.path(), &shell_path);
    let (shell, window) = cx.add_window_view(move |window, cx| AppShell::new(window, cx, launch));
    window.simulate_resize(size(px(1280.), px(800.)));
    window
        .real_condition(&shell, "normal scratch startup finishes", |shell, _| {
            shell.runtime_host.is_some() && shell.destination_restore_finished
        })
        .await;
    let host = window.update(|_, cx| shell.read(cx).runtime_host.as_ref().unwrap().data());
    let runtime = &host.runtime;
    let failures = std::rc::Rc::new(std::cell::Cell::new(0));
    let sidebar = window.update(|window, cx| {
        shell.update(cx, |shell, cx| {
            shell.switch_project(project, "Project".into(), false, cx);
            let count = failures.clone();
            cx.subscribe_in(&shell.sidebar, window, move |_, _, event, _, _| {
                if matches!(event, crate::sidebar::SidebarEvent::ProjectListFailed) {
                    count.set(count.get() + 1);
                }
            })
            .detach();
        });
        shell.read(cx).sidebar.clone()
    });
    window
        .real_condition(&sidebar, "project switcher initial page", |sidebar, _| {
            sidebar.projects().len() == PROJECT_PAGE_SIZE
        })
        .await;
    window
        .real_condition(&shell, "project switcher selection loads", |shell, _| {
            shell
                .runtime_data
                .as_ref()
                .is_some_and(|data| data.project() == project)
                && shell.project_load_task.is_none()
        })
        .await;
    let switcher = project_switcher_bounds(window)[0];
    window.simulate_click(switcher.center(), Modifiers::default());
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
    window
        .real_condition(
            &shell,
            "project switcher continuation failure notification",
            |_, _| failures.get() > before,
        )
        .await;
    assert_switcher_failure(window, "Couldn't load projects.");
    retry_failed_switcher(window, &shell, &failures, "Couldn't load projects.").await;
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
    let runtime = executor
        .block_on(hull_runtime::Runtime::open_local(root))
        .unwrap();
    let project = seed_switcher_projects(root, executor, &runtime);
    let seat = hull_core::SeatId::new();
    executor
        .block_on(runtime.create_seat(project, seat, "Lead".into(), "lead".into()))
        .unwrap();
    let view = executor
        .block_on(runtime.seat_view_snapshot(project, 20))
        .unwrap()
        .seats
        .into_iter()
        .find(|view| view.seat == seat)
        .unwrap();
    let data = crate::runtime_data::RuntimeProjectData::for_test_with_data_dir(
        runtime.clone(),
        executor.handle().clone(),
        project,
        "Project",
        root.canonicalize().unwrap(),
    );
    (runtime, data, view)
}

fn seed_switcher_projects(
    root: &std::path::Path,
    executor: &tokio::runtime::Runtime,
    runtime: &hull_runtime::Runtime,
) -> hull_core::ProjectId {
    let project = hull_core::ProjectId::new();
    let root = root.canonicalize().unwrap();
    executor
        .block_on(runtime.create_project(project, "Project".into(), root.clone()))
        .unwrap();
    let filler_count = PROJECT_PAGE_SIZE - 2;
    let names = std::iter::once("Alpha project".to_owned())
        .chain((0..filler_count).map(|index| format!("Filler project {index:03}")))
        .chain(std::iter::once("Beta project".to_owned()));
    for name in names {
        let directory = root.join(&name);
        std::fs::create_dir(&directory).unwrap();
        executor
            .block_on(runtime.create_project(hull_core::ProjectId::new(), name, directory))
            .unwrap();
    }
    project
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
            .unwrap_or_else(|| panic!("missing switcher action {label}"))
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
            !snapshots
                .iter()
                .any(|item| item.label() == Some("Appearance"))
        );
    });
}

#[gpui::test]
async fn narrow_project_switcher_stays_in_the_titlebar(cx: &mut gpui::TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let (_, window) = mount_normal_narrow_shell(cx, root.path(), px(760.)).await;
    let switchers = project_switcher_bounds(window);
    assert_eq!(
        switchers.len(),
        1,
        "switcher must not be duplicated in the rail"
    );
    assert!(f32::from(switchers[0].origin.y) < super::TITLEBAR_HEIGHT);
    assert!(f32::from(switchers[0].size.width) <= crate::sidebar::SIDEBAR_RAIL_WIDTH);
}

async fn mount_normal_narrow_shell<'a>(
    cx: &'a mut gpui::TestAppContext,
    root: &std::path::Path,
    width: gpui::Pixels,
) -> (gpui::Entity<AppShell>, &'a mut gpui::VisualTestContext) {
    cx.executor().allow_parking();
    cx.update(|cx| {
        crate::theme::init_test_app(cx);
        cx.set_global(KeymapState::default());
    });
    let shell_path = super::startup_tests::controlled_shell(root, "exec /bin/sh -c \"$3\"");
    let launch = super::startup_tests::scratch_launch(root, &shell_path);
    let (shell, window) = cx.add_window_view(move |window, cx| AppShell::new(window, cx, launch));
    window.simulate_resize(size(width, px(800.)));
    window
        .real_condition(&shell, "normal scratch startup finishes", |shell, _| {
            shell.runtime_host.is_some() && shell.destination_restore_finished
        })
        .await;
    (shell, window)
}

#[gpui::test]
async fn narrow_sidebar_toggle_opens_overlay_and_escape_closes_it(cx: &mut gpui::TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let (shell, window) = mount_normal_narrow_shell(cx, root.path(), px(760.)).await;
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
async fn hull_chat_escape_closes_narrow_overlay_from_toggle_focus(cx: &mut gpui::TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let (shell, window) = mount_normal_narrow_shell(cx, root.path(), px(900.)).await;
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
async fn hull_chat_escape_closes_narrow_overlay_from_sidebar_row_focus(
    cx: &mut gpui::TestAppContext,
) {
    let root = tempfile::tempdir().unwrap();
    let (shell, window) = mount_normal_narrow_shell(cx, root.path(), px(900.)).await;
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
async fn crossing_wide_breakpoint_closes_narrow_sidebar_overlay(cx: &mut gpui::TestAppContext) {
    cx.update(|cx| {
        crate::theme::init_test_app(cx);
        cx.set_global(KeymapState::default());
    });
    let (shell, window, _shell_root) = mount_roster_shell(cx).await;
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
async fn shortcut_hands_off_focus_from_narrow_overlay(cx: &mut gpui::TestAppContext) {
    cx.update(|cx| {
        crate::theme::init_test_app(cx);
        cx.set_global(KeymapState::default());
    });
    let (shell, window, _shell_root) = mount_roster_shell(cx).await;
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
async fn sidebar_drag_clamps_and_double_click_resets_width(cx: &mut gpui::TestAppContext) {
    cx.update(|cx| {
        crate::theme::init_test_app(cx);
        cx.set_global(KeymapState::default());
    });
    let (shell, window, _shell_root) = mount_roster_shell(cx).await;
    window.simulate_resize(size(px(1280.), px(800.)));
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
    });
    let edge_x = |window: &mut gpui::VisualTestContext| {
        window.debug_bounds("sidebar-resize").unwrap().center().x
    };
    let default_edge = edge_x(window);
    drag_sidebar(window, 280., 500.);
    window.update(|window, cx| window.draw(cx).clear(cx));
    let wide_edge = default_edge + px(crate::sidebar::SIDEBAR_MAX_WIDTH - SIDEBAR_WIDTH);
    assert_eq!(edge_x(window), wide_edge);

    window.update(|window, cx| {
        shell.update(cx, |shell, cx| shell.open_settings(window, cx));
        window.draw(cx).clear(cx);
    });
    assert_eq!(
        window.debug_bounds("settings-sidebar").unwrap().size.width,
        px(crate::sidebar::SIDEBAR_MAX_WIDTH)
    );
    window.update(|window, cx| {
        shell.update(cx, |shell, cx| shell.return_from_settings(window, cx));
        window.draw(cx).clear(cx);
    });
    assert_eq!(edge_x(window), wide_edge);

    drag_sidebar(window, 330., 120.);
    window.update(|window, cx| window.draw(cx).clear(cx));
    assert_eq!(
        edge_x(window),
        default_edge + px(crate::sidebar::SIDEBAR_MIN_WIDTH - SIDEBAR_WIDTH)
    );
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
    window.update(|window, cx| window.draw(cx).clear(cx));
    assert_eq!(edge_x(window), default_edge);
}

#[gpui::test]
fn matched_width_popover_closes_offscreen_without_stealing_external_focus(
    cx: &mut gpui::TestAppContext,
) {
    use gpui::{FocusHandle, Render};
    struct ScrolledPopover {
        scroll: gpui::ScrollHandle,
        trigger: FocusHandle,
        content_focus: FocusHandle,
        external: FocusHandle,
    }
    impl Render for ScrolledPopover {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let trigger = self.trigger.clone();
            let content_focus = self.content_focus.clone();
            div()
                .child(
                    div()
                        .id("anchor-scroll")
                        .w(px(200.))
                        .h(px(100.))
                        .overflow_y_scroll()
                        .track_scroll(&self.scroll)
                        .child(
                            div().h(px(500.)).child(
                                gpui_kit::base::Popover::new("matched-anchor")
                                    .match_trigger_width(true)
                                    .trigger_with(move |_, _, _| {
                                        div()
                                            .id("matched-trigger")
                                            .track_focus(&trigger)
                                            .size(px(40.))
                                            .child("Open")
                                            .into_any_element()
                                    })
                                    .content(move |_, _, _| {
                                        div()
                                            .id("matched-content-focus")
                                            .track_focus(&content_focus)
                                            .debug_selector(|| "matched-content".into())
                                            .size(px(40.))
                                    }),
                            ),
                        ),
                )
                .child(
                    div()
                        .id("outside")
                        .track_focus(&self.external)
                        .size(px(40.)),
                )
        }
    }
    cx.update(crate::theme::init_test_app);
    let (view, cx) = cx.add_window_view(|_, cx| ScrolledPopover {
        scroll: gpui::ScrollHandle::new(),
        trigger: cx.focus_handle(),
        content_focus: cx.focus_handle(),
        external: cx.focus_handle(),
    });
    cx.update(|window, cx| {
        window.draw(cx).clear(cx);
        let trigger = view.read(cx).trigger.clone();
        trigger.focus(window, cx);
    });
    cx.simulate_click(point(px(20.), px(20.)), Default::default());
    cx.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
    });
    assert!(cx.debug_bounds("matched-content").is_some());
    cx.update(|window, cx| {
        let content_focus = view.read(cx).content_focus.clone();
        content_focus.focus(window, cx);
        view.read(cx).scroll.set_offset(point(px(0.), px(-20.)));
        window.refresh();
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
    });
    assert!(
        cx.debug_bounds("matched-content").is_some(),
        "partially visible anchor keeps popup open"
    );
    cx.update(|window, cx| {
        view.read(cx).scroll.set_offset(point(px(0.), px(-100.)));
        window.refresh();
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
    });
    cx.update(|window, cx| {
        let trigger = view.read(cx).trigger.clone();
        assert_eq!(
            window.focused(cx),
            Some(trigger),
            "menu-owned focus returns to trigger"
        );
        assert_eq!(
            view.read(cx).scroll.offset().y,
            px(-100.),
            "focus restoration does not scroll back"
        );
        view.read(cx).scroll.set_offset(point(px(0.), px(0.)));
        window.refresh();
        window.draw(cx).clear(cx);
    });
    assert!(cx.debug_bounds("matched-content").is_none());
    cx.simulate_click(point(px(20.), px(20.)), Default::default());
    cx.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
    });
    assert!(
        cx.debug_bounds("matched-content").is_some(),
        "visible trigger reopens popup"
    );
    cx.update(|window, cx| {
        let external = view.read(cx).external.clone();
        external.focus(window, cx);
        view.read(cx).scroll.set_offset(point(px(0.), px(-100.)));
        window.refresh();
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        assert_eq!(
            window.focused(cx),
            Some(external),
            "external focus is established"
        );
    });
    cx.update(|window, cx| {
        assert_eq!(
            window.focused(cx),
            Some(view.read(cx).external.clone()),
            "closing does not steal external focus"
        );
    });
    assert!(
        cx.debug_bounds("matched-content").is_none(),
        "offscreen anchor closes popup"
    );
}

pub(crate) async fn mount_inbox_toast_shell(
    cx: &mut gpui::TestAppContext,
    data: crate::runtime_data::RuntimeProjectData,
) -> (
    gpui::Entity<crate::decisions_view::DecisionsView>,
    &mut gpui::VisualTestContext,
    tempfile::TempDir,
) {
    let (shell, window, root) = mount_roster_shell(cx).await;
    let view = window.update(|window, cx| {
        let view = cx.new(|cx| {
            crate::decisions_view::DecisionsView::new(
                &data,
                hull_runtime::DecisionInboxFilter::WaitingOnYou,
                window,
                cx,
            )
        });
        shell.update(cx, |shell, cx| {
            shell.set_destination(AppDestination::Inbox, cx);
            shell.inbox = Some(view.clone());
            cx.notify();
        });
        view
    });
    (view, window, root)
}

pub(crate) async fn mount_routines_toast_shell(
    cx: &mut gpui::TestAppContext,
    data: crate::runtime_data::RuntimeProjectData,
    seat: hull_core::SeatId,
) -> (
    gpui::Entity<crate::routines_view::RoutinesView>,
    &mut gpui::VisualTestContext,
    tempfile::TempDir,
) {
    let (shell, window, root) = mount_roster_shell(cx).await;
    let view = window.update(|window, cx| {
        let view = cx.new(|cx| {
            crate::routines_view::RoutinesView::new(
                data,
                std::collections::HashMap::from([(seat, ("Worker".to_owned(), None))]),
                window,
                cx,
            )
        });
        shell.update(cx, |shell, cx| {
            shell.set_destination(AppDestination::Routines, cx);
            shell.routines_view = Some(view.clone());
            cx.notify();
        });
        view
    });
    (view, window, root)
}
