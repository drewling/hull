use super::*;
use crate::{
    away::footer::{AwayBriefingState, AwayFooterState, AwayFooterStatus},
    decisions::InboxCountState,
    shell::chrome_tests::mount_roster_shell,
    sidebar::{Active, SeatList, SidebarProps, WideFocus},
};
use gpui::{FocusHandle, size};

fn prepare_rail(shell: &gpui::Entity<AppShell>, window: &mut gpui::VisualTestContext, width: f32) {
    prepare_sidebar(shell, window, width >= 960., 0, None);
}

/// The fixture seats plus `extra` copies of the first one, each with a fresh id.
fn with_extra_seats(mut seats: Vec<hull_core::SeatView>, extra: usize) -> Vec<hull_core::SeatView> {
    seats.truncate(
        crate::view_model::fixture_snapshot(crate::view_model::CaptureState::Populated)
            .seats
            .len(),
    );
    let template = seats.first().cloned().expect("fixture has a seat");
    seats.extend((0..extra).map(|_| hull_core::SeatView {
        seat: hull_core::SeatId::new(),
        ..template.clone()
    }));
    seats
}

fn sidebar_props(
    roster_focus: FocusHandle,
    seats: Vec<hull_core::SeatView>,
    selected_project: Option<hull_core::ProjectId>,
    collapsed: bool,
    focused_seat: Option<usize>,
) -> SidebarProps {
    SidebarProps {
        project_name: "Atlas".to_owned(),
        selected_project,
        active: Active::HullChat,
        selected_seat: None,
        rail_index: focused_seat.unwrap_or(0),
        keyboard_navigation: focused_seat.is_some(),
        narrow_detail_focus: false,
        overlay: false,
        collapsed,
        wide_focus: if focused_seat.is_some() {
            WideFocus::Roster
        } else {
            WideFocus::Other
        },
        roster_focus,
        seats: SeatList::Ready(seats),
        no_seats: false,
        screen_loading: false,
        root_issue: None,
        needs_you: None,
        inbox: InboxCountState::Ready(0),
        chat_unread: false,
        away: AwayFooterState {
            status: AwayFooterStatus::Present,
            busy: false,
            briefing: AwayBriefingState::Hidden,
        },
        command_busy: false,
        stop_team: crate::sidebar::StopTeamState::Hidden,
        notice: None,
        switcher_active: false,
    }
}

/// Mounts the sidebar collapsed or expanded, with `extra_seats` more seats than the fixture has.
/// `focused_seat` puts keyboard focus on that seat of the expanded roster.
fn prepare_sidebar(
    shell: &gpui::Entity<AppShell>,
    window: &mut gpui::VisualTestContext,
    collapsed: bool,
    extra_seats: usize,
    focused_seat: Option<usize>,
) {
    let props = window.update(|window, cx| {
        let app_shell = shell.read(cx);
        let roster_focus = app_shell.overlay_focus_handle.clone();
        let seats = with_extra_seats(app_shell.snapshot.seats.clone(), extra_seats);
        let template = seats.first().cloned().expect("fixture has a seat");
        let selected_project = (extra_seats > 0).then_some(template.project);
        let props = sidebar_props(
            roster_focus,
            seats,
            selected_project,
            collapsed,
            focused_seat,
        );
        shell.update(cx, |shell, cx| {
            let project = template.project;
            if shell.runtime_data.is_none() {
                shell.runtime_data = shell
                    .host_runtime_data()
                    .map(|host| host.for_project(project, "Atlas"));
            }
            let mut home = crate::project_home::ProjectHomeModel::new(
                crate::runtime_data::ProjectSelection::new(project, hull_core::CommandId::new()),
                "Atlas",
            );
            home.seats = crate::project_home::ProjectHomeSection::Ready(Vec::new());
            shell.project_home = Some(home);
            if let SeatList::Ready(seats) = &props.seats {
                shell.snapshot.seats.clone_from(seats);
            }
            shell.rail_index = focused_seat.unwrap_or(0);
            shell.ui.roster.keyboard_navigation_active = focused_seat.is_some();
            shell.ui.roster.wide_focus_target = focused_seat.map(|_| WideFocusTarget::Roster);
            shell.destination = AppDestination::HullConversation;
            shell.ui.roster.wide_sidebar_visibility = if collapsed {
                WideSidebarVisibility::Hidden
            } else {
                WideSidebarVisibility::Visible
            };
            shell.ui.roster.sidebar_overlay = false;
            shell.main_content_focus.clone().focus(window, cx);
        });
        props
    });
    window.update(|window, cx| {
        let sidebar = shell.read(cx).sidebar.clone();
        sidebar.update(cx, |sidebar, cx| {
            sidebar.set_props(props, cx);
            cx.notify();
        });
        window.draw(cx).clear(cx);
    });
    // Let the sidebar finish opening or closing, as it does within a moment in the app.
    window
        .executor()
        .advance_clock(std::time::Duration::from_secs(1));
    window.run_until_parked();
    for _ in 0..3 {
        window.update(|window, cx| window.draw(cx).clear(cx));
    }
}

fn rail_tab_stops(
    shell: &gpui::Entity<AppShell>,
    window: &mut gpui::VisualTestContext,
    width: f32,
) -> (Vec<FocusHandle>, Vec<FocusHandle>) {
    let mut stops = Vec::new();
    let mut entered_rail = false;
    for _ in 0..80 {
        window.simulate_keystrokes("tab");
        let (inside_rail, root_focused, focused) = window.update(|window, cx| {
            window.draw(cx).clear(cx);
            let shell = shell.read(cx);
            (
                shell.overlay_focus_handle.contains_focused(window, cx),
                shell.overlay_focus_handle.is_focused(window),
                window.focused(cx),
            )
        });
        if inside_rail && !root_focused {
            entered_rail = true;
            let focused = focused.expect("focused rail item");
            if !stops.contains(&focused) {
                stops.push(focused);
            }
        } else if entered_rail {
            break;
        }
    }
    assert!(entered_rail, "Tab did not reach the rail at {width}px");
    let expected_seats = window.update(|_, cx| shell.read(cx).snapshot.seats.len());
    assert_eq!(
        stops.len(),
        expected_seats + 4,
        "Tab stops must be rail items, not the scroll container"
    );
    let seat_stops = stops[2..expected_seats + 2].to_vec();
    let first_seat = seat_stops.first().expect("rail has a first seat");
    window.update(|window, cx| {
        first_seat.focus(window, cx);
        window.draw(cx).clear(cx);
    });
    assert!(
        window.debug_bounds("focused-rail-seat").is_some(),
        "first seat must follow the fixed navigation items"
    );
    let last_seat = seat_stops.last().expect("rail has a last seat").clone();
    window.update(|window, cx| {
        last_seat.focus(window, cx);
        window.draw(cx).clear(cx);
    });
    let row = window.debug_bounds("rail-seat-last");
    let list = window.debug_bounds("seat-rail-list");
    assert!(
        row.zip(list).is_some_and(|(row, list)| {
            row.origin.y >= list.origin.y
                && row.origin.y + row.size.height <= list.origin.y + list.size.height
        }),
        "Tab focus must scroll the last seat into view"
    );
    (stops, seat_stops)
}

#[gpui::test]
async fn hull_chat_down_roves_from_the_focused_seat_not_a_stale_rail_index(
    cx: &mut gpui::TestAppContext,
) {
    cx.update(|cx| {
        crate::theme::init_test_app(cx);
        cx.set_global(KeymapState::default());
    });
    let (shell, window, _shell_root) = mount_roster_shell(cx).await;
    window.simulate_resize(size(px(1280.), px(800.)));
    prepare_rail(&shell, window, 1280.);
    let (_, seat_stops) = rail_tab_stops(&shell, window, 1280.);
    let focused_seat = seat_stops[2].clone();
    let next_seat = seat_stops[3].clone();
    window.update(|window, cx| {
        shell.update(cx, |shell, cx| {
            shell.rail_index = 0;
            shell.destination = AppDestination::HullConversation;
            cx.notify();
        });
        focused_seat.focus(window, cx);
        window.draw(cx).clear(cx);
    });

    window.simulate_keystrokes("down");
    window.update(|window, cx| window.draw(cx).clear(cx));
    let focus_state = window.update(|window, cx| {
        (
            shell.read(cx).rail_index,
            focused_seat.is_focused(window),
            next_seat.is_focused(window),
        )
    });
    assert_eq!(focus_state, (3, false, true));
}

fn stored_rail_project(
    root: &std::path::Path,
    project: hull_core::ProjectId,
    name: &'static str,
    seat_names: &'static [&'static str],
) -> (
    crate::runtime_data::RuntimeHost,
    crate::runtime_data::RuntimeProjectData,
    Vec<hull_core::SeatView>,
) {
    let host = crate::runtime_data::test_support::start_test_host(root.join("data")).unwrap();
    let data = host.data();
    let project_root = root.join("project");
    std::fs::create_dir_all(&project_root).unwrap();
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let seats = executor
        .block_on(data.submit_project_command(move |runtime| async move {
            runtime
                .create_project(project, name.into(), project_root)
                .await?;
            for &name in seat_names {
                runtime
                    .create_seat(
                        project,
                        hull_core::SeatId::new(),
                        name.into(),
                        "worker".into(),
                    )
                    .await?;
            }
            Ok(runtime.seat_view_snapshot(project, 10).await?.seats)
        }))
        .unwrap();
    (host, data.for_project(project, name), seats)
}

/// A 1280x600 window whose expanded sidebar lists one project, selected, with 40 more seats.
async fn long_roster_window(
    cx: &mut gpui::TestAppContext,
) -> (
    gpui::Entity<AppShell>,
    &mut gpui::VisualTestContext,
    tempfile::TempDir,
    tempfile::TempDir,
    crate::runtime_data::RuntimeHost,
) {
    cx.update(|cx| {
        crate::theme::init_test_app(cx);
        cx.set_global(KeymapState::default());
    });
    let (shell, window, _shell_root) = mount_roster_shell(cx).await;
    window.simulate_resize(size(px(1280.), px(600.)));
    let project = window.update(|_, cx| shell.read(cx).snapshot.seats[0].project);
    let root = tempfile::tempdir().unwrap();
    let (host, data, _) = stored_rail_project(root.path(), project, "Atlas", &[]);
    window.update(|window, cx| {
        shell.update(cx, |shell, cx| {
            shell.runtime_data = Some(data);
            let item = hull_core::ProjectListItem {
                id: project,
                name: "Atlas".into(),
                root: std::env::temp_dir(),
                created_at: hull_core::Timestamp::now(),
                order: 0,
                archived_at: None,
            };
            let sidebar = cx.new(|_| Sidebar::new(vec![item]));
            cx.subscribe_in(&sidebar, window, AppShell::on_sidebar_event)
                .detach();
            shell.sidebar = sidebar;
        });
    });
    prepare_sidebar(&shell, window, false, 40, None);
    (shell, window, _shell_root, root, host)
}

/// Whether a seat row is fully inside the scrolling list, not clipped by its top or bottom edge.
fn seat_visible(window: &mut gpui::VisualTestContext, seat: usize) -> bool {
    // The selector lookup wants a 'static name; leaking a few short test strings is harmless.
    let selector: &'static str = Box::leak(format!("sidebar-seat-{seat}").into_boxed_str());
    let row = window.debug_bounds(selector).expect("seat row is laid out");
    let list = window.debug_bounds("sidebar-list").expect("scrolling list");
    row.top() >= list.top() && row.bottom() <= list.bottom()
}

fn wheel_to_top(window: &mut gpui::VisualTestContext) {
    window.update(|window, cx| {
        let wheel = gpui::ScrollEvent {
            position: gpui::point(px(100.), px(300.)),
            delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.), px(5000.))),
            ..Default::default()
        };
        window.dispatch_event(gpui::InputEvent::to_platform_input(wheel), cx);
    });
    draw(window);
}

fn draw(window: &mut gpui::VisualTestContext) {
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
    });
}

#[gpui::test]
async fn keyboard_focus_keeps_a_late_seat_visible_and_the_wheel_is_not_undone(
    cx: &mut gpui::TestAppContext,
) {
    let (shell, window, _shell_root, _root, _host) = long_roster_window(cx).await;
    assert!(
        !seat_visible(window, 30),
        "seat 30 starts below the viewport"
    );
    prepare_sidebar(&shell, window, false, 40, Some(30));
    draw(window);
    assert!(
        seat_visible(window, 30),
        "focused seat 30 must be scrolled into view"
    );

    // Wheel the list back to the top while seat 30 keeps keyboard focus, then redraw the sidebar.
    wheel_to_top(window);
    window.update(|_, cx| {
        shell
            .read(cx)
            .sidebar
            .clone()
            .update(cx, |_, cx| cx.notify())
    });
    draw(window);
    assert!(
        !seat_visible(window, 30),
        "a redraw must not snap the list back to the focused seat"
    );

    // Moving focus up scrolls to the new seat again.
    prepare_sidebar(&shell, window, false, 40, Some(0));
    draw(window);
    assert!(seat_visible(window, 0));
}

#[gpui::test]
async fn a_long_seat_name_truncates_in_line_with_its_pod_siblings(cx: &mut gpui::TestAppContext) {
    let (shell, window, _shell_root, _root, _host) = long_roster_window(cx).await;
    let long_name = "Scout 2 (duplicate, made by Outreach) checking every listing twice";
    window.update(|_, cx| {
        shell.update(cx, |shell, _| {
            shell.snapshot.seats[1].display_name = long_name.to_owned();
        });
    });
    prepare_sidebar(&shell, window, false, 1, None);
    draw(window);
    let (first, second) = window.update(|_, cx| {
        let seats = &shell.read(cx).snapshot.seats;
        (seats[1].pod.clone(), seats[2].pod.clone())
    });
    let pod = first.expect("fixture seat has a pod");
    assert_eq!(
        second.map(|pod| pod.id),
        Some(pod.id),
        "siblings share a pod"
    );

    let selector = |name: String| -> &'static str { Box::leak(name.into_boxed_str()) };
    let label = window
        .debug_bounds(selector(format!("sidebar-pod-{}", pod.name)))
        .expect("the pod's name labels its seats");
    let long = window
        .debug_bounds(selector(format!("sidebar-seat-name-{long_name}")))
        .expect("long name is laid out");
    let sibling = window
        .debug_bounds("sidebar-seat-name-researcher")
        .expect("sibling name is laid out");
    let row = window
        .debug_bounds("sidebar-seat-1")
        .expect("long seat row");
    assert!(
        label.bottom() <= long.top(),
        "the pod label sits above its seats"
    );
    assert_eq!(long.left(), sibling.left(), "names start in one column");
    assert_eq!(
        long.size.height, sibling.size.height,
        "rows keep one height"
    );
    assert!(
        long.right() <= row.right(),
        "the long name truncates inside its row"
    );
}

fn relist_seats(
    shell: &gpui::Entity<AppShell>,
    window: &mut gpui::VisualTestContext,
    seats: Vec<hull_core::SeatView>,
    project: hull_core::ProjectId,
) {
    window.update(|window, cx| {
        shell.update(cx, |shell, cx| {
            if shell
                .runtime_data
                .as_ref()
                .map(super::RuntimeProjectData::project)
                != Some(project)
            {
                shell.runtime_data = shell
                    .host_runtime_data()
                    .map(|host| host.for_project(project, "Atlas"));
                let mut home = crate::project_home::ProjectHomeModel::new(
                    crate::runtime_data::ProjectSelection::new(
                        project,
                        hull_core::CommandId::new(),
                    ),
                    "Atlas",
                );
                home.seats = crate::project_home::ProjectHomeSection::Ready(Vec::new());
                shell.project_home = Some(home);
            }
            shell.snapshot.seats = seats;
            shell.sync_sidebar(cx);
        });
        window.draw(cx).clear(cx);
    });
}

fn seat_row_height(window: &mut gpui::VisualTestContext, index: usize) -> f32 {
    let selector: &'static str = Box::leak(format!("sidebar-seat-{index}").into_boxed_str());
    f32::from(
        window
            .debug_bounds(selector)
            .unwrap_or_else(|| panic!("seat row {index} is laid out"))
            .size
            .height,
    )
}

#[gpui::test]
async fn a_seat_added_while_open_grows_in_but_a_switched_project_lists_at_once(
    cx: &mut gpui::TestAppContext,
) {
    let (shell, window, _shell_root, _root, _host) = long_roster_window(cx).await;
    prepare_sidebar(&shell, window, false, 1, None);
    let mut seats = window.update(|_, cx| shell.read(cx).snapshot.seats.clone());
    seats.truncate(3);
    let project = seats[0].project;
    let last = seats.len();
    let settled = seat_row_height(window, last - 1);

    seats.push(hull_core::SeatView {
        seat: hull_core::SeatId::new(),
        ..seats[0].clone()
    });
    relist_seats(&shell, window, seats.clone(), project);
    assert!(
        seat_row_height(window, last) < settled,
        "the new seat starts collapsed"
    );
    assert_eq!(
        seat_row_height(window, 0),
        seat_row_height(window, 1),
        "seats already listed do not move"
    );
    window
        .executor()
        .advance_clock(std::time::Duration::from_millis(400));
    draw(window);
    assert_eq!(
        seat_row_height(window, last),
        settled,
        "the entrance settles at full height"
    );

    // After a project switch, coming back lists its seats at once, as on launch, even one added meanwhile.
    let other = hull_core::ProjectId::new();
    let elsewhere = vec![hull_core::SeatView {
        project: other,
        seat: hull_core::SeatId::new(),
        ..seats[0].clone()
    }];
    relist_seats(&shell, window, elsewhere, other);
    seats.push(hull_core::SeatView {
        seat: hull_core::SeatId::new(),
        ..seats[0].clone()
    });
    relist_seats(&shell, window, seats, project);
    assert_eq!(seat_row_height(window, last + 1), settled);
}

#[gpui::test]
async fn with_reduce_motion_a_new_seat_appears_at_full_height(cx: &mut gpui::TestAppContext) {
    let (shell, window, _shell_root, _root, _host) = long_roster_window(cx).await;
    prepare_sidebar(&shell, window, false, 1, None);
    let mut seats = window.update(|_, cx| shell.read(cx).snapshot.seats.clone());
    seats.truncate(3);
    let project = seats[0].project;
    let settled = seat_row_height(window, seats.len() - 1);
    window.update(|_, cx| cx.set_reduce_motion(true));
    seats.push(hull_core::SeatView {
        seat: hull_core::SeatId::new(),
        ..seats[0].clone()
    });
    relist_seats(&shell, window, seats.clone(), project);
    assert_eq!(seat_row_height(window, seats.len() - 1), settled);
}

#[gpui::test]
async fn clicking_a_seat_leaves_the_roster_where_it_is(cx: &mut gpui::TestAppContext) {
    let (shell, window, _shell_root, _root, _host) = long_roster_window(cx).await;
    // Keyboard focus took the list to seat 29; the mouse then takes over.
    prepare_sidebar(&shell, window, false, 40, Some(29));
    draw(window);
    window.update(|window, cx| {
        let wheel = gpui::ScrollEvent {
            position: gpui::point(px(100.), px(300.)),
            delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.), px(14.))),
            ..Default::default()
        };
        window.dispatch_event(gpui::InputEvent::to_platform_input(wheel), cx);
    });
    draw(window);
    let list = window.debug_bounds("sidebar-list").expect("scrolling list");
    // A seat cut off by the bottom edge is the one a reveal request would move.
    let (target, row) = (0..41)
        .find_map(|seat| {
            let selector: &'static str = Box::leak(format!("sidebar-seat-{seat}").into_boxed_str());
            let row = window.debug_bounds(selector)?;
            (row.top() < list.bottom() - px(8.) && row.bottom() > list.bottom())
                .then_some((seat, row))
        })
        .expect("a seat is cut off by the bottom edge");
    let point = gpui::point(row.center().x, (row.top() + list.bottom()) / 2.);
    window.simulate_click(point, gpui::Modifiers::default());
    window.run_until_parked();
    draw(window);
    assert_eq!(
        window.update(|_, cx| shell.read(cx).selected_index),
        Some(target),
        "the click selected the seat"
    );
    let selector: &'static str = Box::leak(format!("sidebar-seat-{target}").into_boxed_str());
    assert_eq!(
        window.debug_bounds(selector).expect("seat row").top(),
        row.top(),
        "clicking a seat must not scroll the roster"
    );
}
