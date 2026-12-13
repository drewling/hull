use super::*;
use crate::{sidebar::PROJECT_PAGE_SIZE, test_wait::RealCondition as _};
use gpui::{Modifiers, MouseButton, point, size};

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
        added_folders: Vec::new(),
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
        },
    ]);
    shell.project_home = Some(home);
    shell.sync_sidebar(cx);
    cx.notify();
}

#[gpui::test]
async fn project_mission_and_slice_rows_open_with_keyboard(test_cx: &mut gpui::TestAppContext) {
    test_cx.executor().allow_parking();
    test_cx.update(|cx| {
        crate::theme::init_test_app(cx);
        cx.set_global(KeymapState::default());
    });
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
            shell.main_content_focus.focus(window, cx);
        });
        window.draw(cx).clear(cx);
    });
    window.simulate_keystrokes("j");
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item.label() == Some("Release, 1 waiting on you")
                    && item.focused() == Some(true))
        );
    });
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
    // Focus moves into the mission page, so Tab starts at Back.
    window.simulate_keystrokes("tab");
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item.label() == Some("Back to Project") && item.focused() == Some(true))
        );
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

#[gpui::test]
fn project_home_ignores_a_late_inbox_click_after_switching_projects(cx: &mut gpui::TestAppContext) {
    use crate::project_home::{PROJECT_HOME_QUESTION_LIMIT, ProjectHomeModel, ProjectHomeSection};
    let home = || {
        let selection = crate::runtime_data::ProjectSelection::new(
            hull_core::ProjectId::new(),
            hull_core::CommandId::new(),
        );
        let mut home = ProjectHomeModel::new(selection, "Project");
        home.needs_you = ProjectHomeSection::Ready(
            (0..=PROJECT_HOME_QUESTION_LIMIT)
                .map(|_| crate::decisions::test_support::fixture().0)
                .collect(),
        );
        home
    };
    let (first, second) = (home(), home());
    let view = cx.new(project_home_view::ProjectHomeView::new);
    view.update(cx, |view, cx| {
        view.sync(Some(&first), cx);
        let old = ProjectHomeRow::Inbox(first.project);
        assert!(view.open(old, cx));
        view.sync(Some(&second), cx);
        assert!(!view.row_focus().contains_key(&old));
        assert!(!view.open(old, cx));
        assert!(view.open(ProjectHomeRow::Inbox(second.project), cx));
    });
}

#[gpui::test]
async fn project_home_selection_survives_mission_changes_and_failed_retry(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    test_cx.update(|cx| {
        crate::theme::init_test_app(cx);
        cx.set_global(KeymapState::default());
    });
    let root = tempfile::tempdir().unwrap();
    let executor = tokio::runtime::Runtime::new().unwrap();
    let (_runtime, data, seat) = seat_fixture(root.path(), &executor);
    let project = seat.project;
    let mission = |name: &str| hull_core::ProjectMission {
        id: hull_core::MissionId::new(),
        name: name.into(),
        goal: None,
        done_condition: None,
        needs_you_count: 1,
        slices: Vec::new(),
    };
    let (first, second, added) = (mission("First"), mission("Second"), mission("Added"));
    let tree = |missions: Vec<hull_core::ProjectMission>| {
        crate::project_home::ProjectHomeSection::Ready(hull_core::ProjectMissionSnapshot {
            project,
            missions,
        })
    };
    let (shell, window, _shell_root) = mount_roster_shell(test_cx).await;
    window.simulate_resize(size(px(1280.), px(800.)));
    window.update(|window, cx| {
        shell.update(cx, |shell, cx| {
            mount_seat_project(shell, data, seat, window, cx);
            let home = shell.project_home.as_mut().unwrap();
            home.mission_tree = tree(vec![first.clone(), second.clone()]);
            shell.set_destination(AppDestination::ProjectHome, cx);
            shell.main_content_focus.focus(window, cx);
        });
        window.draw(cx).clear(cx);
    });
    window.simulate_keystrokes("j");
    // A failed section hides every mission; its retry and a live change bring them back.
    for section in [
        crate::project_home::ProjectHomeSection::Failed(
            crate::runtime_data::ProjectLoadError::Busy,
        ),
        tree(vec![added.clone(), first.clone(), second.clone()]),
    ] {
        window.update(|window, cx| {
            shell.update(cx, |shell, cx| {
                shell.project_home.as_mut().unwrap().mission_tree = section;
                shell.sync_project_home_rows(cx);
                cx.notify();
            });
            window.draw(cx).clear(cx);
        });
    }
    window.update(|window, cx| {
        let focus = shell.read(cx).main_content_focus.clone();
        focus.focus(window, cx);
    });
    window.simulate_keystrokes("j");
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item.label() == Some("Second, 1 waiting on you")
                    && item.focused() == Some(true)),
            "the selection stayed on First, so J moves to Second"
        );
    });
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
async fn sidebar_divider_resizes_with_arrow_keys_within_limits(cx: &mut gpui::TestAppContext) {
    cx.update(|cx| {
        crate::theme::init_test_app(cx);
        cx.bind_keys(crate::components::horizontal_divider_bindings());
    });
    let (shell, window, _shell_root) = mount_roster_shell(cx).await;
    window.simulate_resize(size(px(1280.), px(800.)));
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let focus = shell.read(cx).sidebar_resize_focus.clone();
        focus.focus(window, cx);
        window.draw(cx).clear(cx);
        let labels = gpui_kit::base::test_support::snapshots(window);
        assert!(
            labels
                .iter()
                .any(|item| item.label() == Some("Resize sidebar"))
        );
    });
    let width = |window: &mut gpui::VisualTestContext| {
        window.update(|_, cx| shell.read(cx).sidebar.read(cx).width())
    };
    let start = width(window);
    window.simulate_keystrokes("right");
    assert_eq!(width(window), start + crate::theme::spacing::SM);
    for _ in 0..40 {
        window.simulate_keystrokes("left");
    }
    assert_eq!(width(window), crate::sidebar::SIDEBAR_MIN_WIDTH);
    for _ in 0..40 {
        window.simulate_keystrokes("right");
    }
    assert_eq!(width(window), crate::sidebar::SIDEBAR_MAX_WIDTH);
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
    window.simulate_keystrokes("down down down down enter");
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
    window.simulate_event(gpui::ScrollEvent {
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
    seed_switcher_projects(&root);
    let runtime = executor
        .block_on(hull_runtime::Runtime::open_local(root.path()))
        .unwrap();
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
    executor
        .block_on(runtime.shutdown(hull_runtime::ShutdownMode::Drain))
        .unwrap();
}

fn seed_switcher_projects(root: &tempfile::TempDir) -> hull_core::ProjectId {
    let project = hull_core::ProjectId::new();
    let beta = hull_core::ProjectId::new();
    for id in [project, beta] {
        std::fs::create_dir(root.path().join(id.to_string())).unwrap();
    }
    let names = std::iter::once("Alpha project".to_owned())
        .chain((0..PROJECT_PAGE_SIZE - 2).map(|index| format!("Filler project {index:03}")));
    crate::runtime_data::test_support::seed_project_list(
        root,
        std::iter::once((project, "Project".to_owned()))
            .chain(names.map(|name| (hull_core::ProjectId::new(), name)))
            .chain(std::iter::once((beta, "Beta project".to_owned()))),
    );
    project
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
async fn retrying_two_failed_home_sections_keeps_both_reads_and_ignores_them_after_a_switch(
    test_cx: &mut gpui::TestAppContext,
) {
    use crate::project_home::ProjectHomeSection::{Failed, Loading, Ready};
    use crate::runtime_data::ProjectLoadError::Busy;
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let executor = tokio::runtime::Runtime::new().unwrap();
    let (_runtime, data, seat) = seat_fixture(root.path(), &executor);
    let project = seat.project;
    let (shell, window, _shell_root) = mount_roster_shell(test_cx).await;
    window.update(|window, cx| {
        shell.update(cx, |shell, cx| {
            mount_seat_project(shell, data.clone(), seat, window, cx);
            drop(shell.project_home_task.take());
            shell.set_destination(AppDestination::ProjectHome, cx);
            drop(shell.project_home_task.take());
            let home = shell.project_home.as_mut().unwrap();
            home.metadata = Failed(Busy);
            home.seats = Failed(Busy);
            home.mission_tree = Ready(hull_core::ProjectMissionSnapshot {
                project,
                missions: Vec::new(),
            });
            let selection = home.selection;
            let (metadata_read, seats_read) = (home.metadata_read, home.seats_read);
            shell.retry_project_metadata(selection, metadata_read, cx);
            shell.retry_project_seats(selection, seats_read, cx);
            let home = shell.project_home.as_ref().unwrap();
            assert!(matches!(home.metadata, Loading) && matches!(home.seats, Loading));
            assert!(matches!(home.mission_tree, Ready(_)));
            assert!(shell.project_metadata_task.is_some() && shell.project_seats_task.is_some());
            // The user opens the project again before either read returns.
            let reopened =
                crate::runtime_data::ProjectSelection::new(project, hull_core::CommandId::new());
            let mut next = crate::project_home::ProjectHomeModel::new(reopened, "Project");
            next.metadata = Failed(Busy);
            next.seats = Failed(Busy);
            shell.project_home = Some(next);
        })
    });
    window.run_until_parked();
    window.update(|_, cx| {
        let shell = shell.read(cx);
        let home = shell.project_home.as_ref().unwrap();
        assert!(
            matches!(home.metadata, Failed(Busy)),
            "old metadata read leaked"
        );
        assert!(matches!(home.seats, Failed(Busy)), "old seats read leaked");
    });
}

#[gpui::test]
async fn switching_seats_keeps_the_previous_chat_until_the_new_one_has_its_history(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let (runtime, data, first) = seat_fixture(root.path(), &executor);
    let second = hull_core::SeatId::new();
    executor
        .block_on(runtime.create_seat(first.project, second, "Reviewer".into(), "reviewer".into()))
        .unwrap();
    let seats = executor
        .block_on(runtime.seat_view_snapshot(first.project, 20))
        .unwrap()
        .seats;
    let (shell, window, _shell_root) = mount_roster_shell(test_cx).await;
    window.update(|window, cx| {
        shell.update(cx, |shell, cx| {
            mount_seat_project(shell, data.clone(), first.clone(), window, cx);
            shell.snapshot.seats = seats;
            shell.selected_index = Some(
                shell
                    .snapshot
                    .seats
                    .iter()
                    .position(|seat| seat.seat == first.seat)
                    .unwrap(),
            );
            shell.set_destination(AppDestination::Seats, cx);
            shell.sync_seat_view(window, cx);
        })
    });
    window
        .real_condition(&shell, "first seat history loaded", |shell, cx| {
            shell
                .seat_view
                .as_ref()
                .is_some_and(|view| view.read(cx).is_history_settled(cx))
        })
        .await;
    let first_view = window.update(|_, cx| shell.read(cx).seat_view.clone().unwrap());

    window.update(|window, cx| {
        shell.update(cx, |shell, cx| {
            shell.selected_index = shell
                .snapshot
                .seats
                .iter()
                .position(|seat| seat.seat == second);
            shell.sync_seat_view(window, cx);
        })
    });
    let (outgoing, current) = window.update(|_, cx| {
        let shell = shell.read(cx);
        (shell.outgoing_seat_view.clone(), shell.seat_view.clone())
    });
    assert_eq!(outgoing, Some(first_view), "the old chat stays drawn");
    assert_ne!(current, outgoing);

    window
        .real_condition(&shell, "second seat history loaded", |shell, _| {
            shell.outgoing_seat_view.is_none()
        })
        .await;
}

/// A seat's Terminal keeps running while another seat is shown: a command started before the
/// switch finishes in the same session, which the seat shows again on return at the height it was
/// left and with keys going to the shell. Deleting the seat ends its session.
#[gpui::test]
async fn switching_seats_keeps_each_seats_terminal_running(test_cx: &mut gpui::TestAppContext) {
    const SHELL_WAIT: std::time::Duration = std::time::Duration::from_secs(20);
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let (shell, window, root) = mount_roster_shell(test_cx).await;
    // The seats live in the shell's own Runtime, which opens their Terminal folders.
    let host = window.update(|_, cx| shell.read(cx).host_runtime_data().unwrap());
    let project = hull_core::ProjectId::new();
    let [first_seat, second] = [hull_core::SeatId::new(), hull_core::SeatId::new()];
    executor
        .block_on(
            host.runtime
                .create_project(project, "Project".into(), root.path().to_owned()),
        )
        .unwrap();
    for (seat, name) in [(first_seat, "Builder"), (second, "Reviewer")] {
        executor
            .block_on(
                host.runtime
                    .create_seat(project, seat, name.into(), "worker".into()),
            )
            .unwrap();
    }
    let seats = executor
        .block_on(host.runtime.seat_view_snapshot(project, 20))
        .unwrap()
        .seats;
    let first = seats
        .iter()
        .find(|seat| seat.seat == first_seat)
        .unwrap()
        .clone();
    let data = host.for_project(project, "Project");
    let first_target = SeatViewTarget {
        project: Some(first.project),
        seat: first.seat,
    };
    let select = |seat: hull_core::SeatId, window: &mut gpui::VisualTestContext| {
        window.update(|window, cx| {
            shell.update(cx, |shell, cx| {
                shell.selected_index = shell.snapshot.seats.iter().position(|s| s.seat == seat);
                shell.sync_seat_view(window, cx);
            });
        });
    };
    let (done, kept) = (root.path().join("done.txt"), root.path().join("k"));
    window.update(|window, cx| {
        shell.update(cx, |shell, cx| {
            mount_seat_project(shell, data.clone(), first.clone(), window, cx);
            shell.snapshot.seats = seats;
            shell.set_destination(AppDestination::Seats, cx);
        });
    });
    select(first.seat, window);
    window.update(|window, cx| {
        let view = shell.read(cx).seat_view.clone().unwrap();
        view.update(cx, |view, cx| view.open_terminal(window, cx));
    });
    window
        .real_condition_for(&shell, SHELL_WAIT, "Terminal opens", |shell, _| {
            shell.seat_terminals.contains_key(&first_target)
        })
        .await;
    let session = window.update(|_, cx| shell.read(cx).seat_terminals[&first_target].0.clone());
    window.write_to_clipboard(gpui::ClipboardItem::new_string(format!(
        "sleep 1; echo done > '{}'",
        done.display()
    )));
    window.simulate_keystrokes("cmd-v enter");
    // Drag the panel's top edge up to make it taller.
    window.update(|window, cx| window.draw(cx).clear(cx));
    let panel = window.debug_bounds("terminal-panel").unwrap();
    let edge = point(panel.center().x, panel.origin.y);
    window.simulate_mouse_down(edge, MouseButton::Left, Modifiers::default());
    for step in 1..=4 {
        let to = point(edge.x, edge.y - px(20. * step as f32));
        window.simulate_mouse_move(to, Some(MouseButton::Left), Modifiers::default());
    }
    window.simulate_mouse_up(
        point(edge.x, edge.y - px(80.)),
        MouseButton::Left,
        Modifiers::default(),
    );
    window.update(|window, cx| window.draw(cx).clear(cx));
    let height = window.debug_bounds("terminal-panel").unwrap().size.height;
    assert!(height > panel.size.height, "the drag made the panel taller");

    select(second, window);
    window
        .real_condition_for(&shell, SHELL_WAIT, "the other seat is shown", |shell, _| {
            shell.outgoing_seat_view.is_none()
        })
        .await;
    window.update(|window, cx| window.draw(cx).clear(cx));
    assert!(
        window.debug_bounds("terminal-panel").is_none(),
        "the other seat shows no Terminal"
    );
    window
        .real_condition_for(&shell, SHELL_WAIT, "the hidden command finishes", |_, _| {
            done.exists()
        })
        .await;

    select(first.seat, window);
    window
        .real_condition_for(&shell, SHELL_WAIT, "the first seat is shown", |shell, _| {
            shell.outgoing_seat_view.is_none()
        })
        .await;
    window.update(|window, cx| window.draw(cx).clear(cx));
    assert_eq!(
        window
            .debug_bounds("terminal-panel")
            .map(|panel| panel.size.height),
        Some(height),
        "returning shows the seat's Terminal at the height it was left"
    );
    window.update(|_, cx| {
        let shell = shell.read(cx);
        assert_eq!(
            shell.seat_terminals[&first_target].0, session,
            "the same session"
        );
    });
    // The terminal had focus when the seat was left, so typing goes to the shell again.
    window.write_to_clipboard(gpui::ClipboardItem::new_string(format!(
        "cd '{}'",
        root.path().display()
    )));
    window.simulate_keystrokes("cmd-v enter t o u c h space k enter");
    window
        .real_condition_for(&shell, SHELL_WAIT, "typed keys reach the shell", |_, _| {
            kept.exists()
        })
        .await;

    // An agent removes the first seat while the other one is shown.
    select(second, window);
    let ended = session.downgrade();
    drop(session);
    window.update(|_, cx| {
        shell.update(cx, |shell, cx| {
            let mut snapshot = executor
                .block_on(host.runtime.seat_view_snapshot(project, 20))
                .unwrap();
            snapshot.seats.retain(|seat| seat.seat != first_seat);
            shell.apply_project_event_seat_snapshot(&snapshot, cx);
        });
    });
    window
        .real_condition_for(
            &shell,
            SHELL_WAIT,
            "the old chat is released",
            |shell, _| shell.outgoing_seat_view.is_none(),
        )
        .await;
    window.run_until_parked();
    window.update(|_, cx| {
        assert!(!shell.read(cx).seat_terminals.contains_key(&first_target));
        assert!(
            ended.upgrade().is_none(),
            "the deleted seat's shell is ended"
        );
    });
}

/// A message waiting for a busy seat is still offered for Take back after the user switches to
/// another seat and returns, and taking it back puts it ahead of a newer draft.
#[gpui::test]
async fn switching_seats_keeps_a_queued_message_that_can_be_taken_back(
    test_cx: &mut gpui::TestAppContext,
) {
    const SHELL_WAIT: std::time::Duration = std::time::Duration::from_secs(20);
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let root = tempfile::tempdir().unwrap();
    let (release, request_seen, server) =
        crate::runtime_data::test_support::gated_provider(root.path(), 1, Some("wrong database"));
    let (shell, window) = mount_roster_shell_at(test_cx, root.path()).await;
    let host = window.update(|_, cx| shell.read(cx).host_runtime_data().unwrap());
    let project = hull_core::ProjectId::new();
    let [first_seat, second] = [hull_core::SeatId::new(), hull_core::SeatId::new()];
    executor
        .block_on(
            host.runtime
                .create_project(project, "Project".into(), root.path().to_owned()),
        )
        .unwrap();
    for (seat, name) in [(first_seat, "Builder"), (second, "Reviewer")] {
        executor
            .block_on(
                host.runtime
                    .create_seat(project, seat, name.into(), "worker".into()),
            )
            .unwrap();
    }
    let seats = executor
        .block_on(host.runtime.seat_view_snapshot(project, 20))
        .unwrap()
        .seats;
    let first = seats
        .iter()
        .find(|seat| seat.seat == first_seat)
        .unwrap()
        .clone();
    let data = host.for_project(project, "Project");
    let waiting = || {
        host.runtime
            .queued_seat_messages(Some(project), first_seat)
            .unwrap()
            .len()
    };
    let select = |seat: hull_core::SeatId, window: &mut gpui::VisualTestContext| {
        window.update(|window, cx| {
            shell.update(cx, |shell, cx| {
                shell.selected_index = shell.snapshot.seats.iter().position(|s| s.seat == seat);
                shell.sync_seat_view(window, cx);
            });
        });
    };
    window.update(|window, cx| {
        shell.update(cx, |shell, cx| {
            mount_seat_project(shell, data.clone(), first.clone(), window, cx);
            shell.snapshot.seats = seats;
            shell.set_destination(AppDestination::Seats, cx);
        });
    });
    select(first_seat, window);
    window
        .real_condition_for(&shell, SHELL_WAIT, "the seat history loads", |shell, cx| {
            shell
                .seat_view
                .as_ref()
                .is_some_and(|view| view.read(cx).is_history_settled(cx))
        })
        .await;
    let send = |text: &str, window: &mut gpui::VisualTestContext| {
        window.update(|window, cx| {
            let view = shell.read(cx).seat_view.clone().unwrap();
            view.update(cx, |view, cx| view.focus_composer(window, cx));
        });
        window.simulate_input(text);
        window.simulate_keystrokes("enter");
    };
    send("first message", window);
    // The seat is busy once its first run starts, so the next message waits.
    window
        .real_condition_for(&shell, SHELL_WAIT, "the seat is busy", |_, _| {
            executor
                .block_on(host.runtime.active_seat_run(Some(project), first_seat))
                .unwrap()
                .is_some()
        })
        .await;
    // A message sent while the first is still being handed over would be ignored.
    let deadline = std::time::Instant::now() + SHELL_WAIT;
    while window.update(|window, cx| {
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .iter()
            .any(|item| item.value() == Some("first message"))
    }) {
        assert!(
            std::time::Instant::now() < deadline,
            "timed out waiting for the first message to be handed over"
        );
        window.run_until_parked();
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    // The provider holds the first request, so the seat cannot read a queued message before this.
    request_seen
        .recv_timeout(std::time::Duration::from_secs(10))
        .expect("the provider receives the first request");
    send("use the wrong database", window);
    window
        .real_condition_for(&shell, SHELL_WAIT, "the message waits", |_, _| {
            waiting() == 1
        })
        .await;

    select(second, window);
    window
        .real_condition_for(&shell, SHELL_WAIT, "the other seat is shown", |shell, _| {
            shell.outgoing_seat_view.is_none()
        })
        .await;
    select(first_seat, window);
    window
        .real_condition_for(&shell, SHELL_WAIT, "the first seat is shown", |shell, _| {
            shell.outgoing_seat_view.is_none()
        })
        .await;
    window.update(|window, cx| window.draw(cx).clear(cx));
    let take_back = window
        .debug_bounds("seat-chat.take-back-0")
        .expect("returning shows Take back for the waiting message")
        .center();

    window.simulate_input("also run the tests");
    window.simulate_click(take_back, Modifiers::default());
    window
        .real_condition_for(&shell, SHELL_WAIT, "the message is taken back", |_, _| {
            waiting() == 0
        })
        .await;
    // Runtime hands the message back before the view puts it in the composer.
    let deadline = std::time::Instant::now() + SHELL_WAIT;
    while !window.update(|window, cx| {
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .iter()
            .any(|item| item.value() == Some("use the wrong database\n\nalso run the tests"))
    }) {
        assert!(
            std::time::Instant::now() < deadline,
            "timed out waiting for the taken back message in the composer"
        );
        window.run_until_parked();
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    release.send(()).unwrap();
    server.join().unwrap();
}

/// Text typed into a seat's composer and not sent is still there after switching to another seat
/// and straight back.
#[gpui::test]
async fn switching_seats_keeps_an_unsent_draft(test_cx: &mut gpui::TestAppContext) {
    const SHELL_WAIT: std::time::Duration = std::time::Duration::from_secs(20);
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let root = tempfile::tempdir().unwrap();
    let (shell, window) = mount_roster_shell_at(test_cx, root.path()).await;
    let host = window.update(|_, cx| shell.read(cx).host_runtime_data().unwrap());
    let project = hull_core::ProjectId::new();
    let [first_seat, second] = [hull_core::SeatId::new(), hull_core::SeatId::new()];
    executor
        .block_on(
            host.runtime
                .create_project(project, "Project".into(), root.path().to_owned()),
        )
        .unwrap();
    for (seat, name) in [(first_seat, "Builder"), (second, "Reviewer")] {
        executor
            .block_on(
                host.runtime
                    .create_seat(project, seat, name.into(), "worker".into()),
            )
            .unwrap();
    }
    let seats = executor
        .block_on(host.runtime.seat_view_snapshot(project, 20))
        .unwrap()
        .seats;
    let first = seats
        .iter()
        .find(|seat| seat.seat == first_seat)
        .unwrap()
        .clone();
    let data = host.for_project(project, "Project");
    let select = |seat: hull_core::SeatId, window: &mut gpui::VisualTestContext| {
        window.update(|window, cx| {
            shell.update(cx, |shell, cx| {
                shell.selected_index = shell.snapshot.seats.iter().position(|s| s.seat == seat);
                shell.sync_seat_view(window, cx);
            });
        });
    };
    window.update(|window, cx| {
        shell.update(cx, |shell, cx| {
            mount_seat_project(shell, data.clone(), first.clone(), window, cx);
            shell.snapshot.seats = seats;
            shell.set_destination(AppDestination::Seats, cx);
        });
    });
    select(first_seat, window);
    window
        .real_condition_for(&shell, SHELL_WAIT, "the seat history loads", |shell, cx| {
            shell
                .seat_view
                .as_ref()
                .is_some_and(|view| view.read(cx).is_history_settled(cx))
        })
        .await;
    window.update(|window, cx| {
        let view = shell.read(cx).seat_view.clone().unwrap();
        view.update(cx, |view, cx| view.focus_composer(window, cx));
    });
    window.simulate_input("queued alpha");
    for _ in 0..3 {
        select(second, window);
        select(first_seat, window);
    }
    let kept = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .iter()
            .any(|item| item.value() == Some("queued alpha"))
    });
    assert!(kept, "the composer keeps the unsent draft");
}

#[gpui::test]
async fn escape_cancels_the_rename_dialog_like_cancel_and_allows_reopening(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.update(crate::theme::init_test_app);
    let (shell, window, _root) = mount_roster_shell(test_cx).await;
    let project = hull_core::ProjectId::new();
    for _ in 0..2 {
        window.update(|window, cx| {
            shell.update(cx, |shell, cx| shell.rename_project(project, window, cx));
            window.draw(cx).clear(cx);
        });
        window.update(|_, cx| assert!(shell.read(cx).rename_dialog.is_some()));
        window.simulate_keystrokes("escape");
        window.run_until_parked();
        window.update(|window, cx| {
            window.draw(cx).clear(cx);
            let shell = shell.read(cx);
            assert!(shell.rename_dialog.is_none() && shell.rename_project.is_none());
        });
    }
}
