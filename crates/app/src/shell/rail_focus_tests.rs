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
        locate_folder: false,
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
                added_folders: Vec::new(),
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
async fn only_a_loaded_open_project_can_show_an_empty_roster(cx: &mut gpui::TestAppContext) {
    let (shell, window, _shell_root, _root, _host) = long_roster_window(cx).await;
    for (availability, selected, empty) in [
        (crate::view_model::RosterAvailability::Loading, true, false),
        (crate::view_model::RosterAvailability::Available, true, true),
        (
            crate::view_model::RosterAvailability::Available,
            false,
            false,
        ),
    ] {
        window.update(|_, cx| {
            shell.update(cx, |shell, cx| {
                shell.snapshot.seats.clear();
                shell.snapshot.availability = availability;
                if !selected {
                    shell.runtime_data = None;
                }
                shell.sync_sidebar(cx);
            });
        });
        draw(window);
        window.update(|window, _| {
            assert_eq!(
                gpui_kit::base::test_support::snapshots(window)
                    .iter()
                    .any(|item| item.visible() && item.label() == Some("No seats yet")),
                empty
            );
        });
    }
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

fn show_briefing(
    shell: &gpui::Entity<AppShell>,
    window: &mut gpui::VisualTestContext,
    briefing: AwayBriefingState,
) {
    window.update(|window, cx| {
        let interval =
            (briefing == AwayBriefingState::Available).then(|| hull_core::AwayInterval {
                id: hull_core::AwayIntervalId::new(),
                policy_revision: hull_core::AwayPolicyRevision::FIRST,
                started_at: hull_core::Timestamp::now(),
                ended: None,
            });
        shell.read(cx).away.clone().update(cx, |away, cx| {
            away.interval = interval;
            cx.notify();
        });
        window.draw(cx).clear(cx);
    });
}

fn briefing_height(window: &mut gpui::VisualTestContext) -> Option<f32> {
    window.update(|window, cx| window.draw(cx).clear(cx));
    window
        .debug_bounds("away-briefing-row")
        .map(|bounds| bounds.size.height.into())
}

fn briefing_icon_width(window: &mut gpui::VisualTestContext) -> f32 {
    window
        .debug_bounds("away-briefing-reopen-icon")
        .expect("briefing icon")
        .size
        .width
        .into()
}

#[gpui::test]
async fn briefing_row_eases_in_and_out_and_reverses_from_where_it_is(
    cx: &mut gpui::TestAppContext,
) {
    cx.update(|cx| {
        crate::theme::init_test_app(cx);
        cx.set_global(KeymapState::default());
    });
    let (shell, window, _shell_root) = mount_roster_shell(cx).await;
    window.simulate_resize(size(px(1280.), px(800.)));
    prepare_sidebar(&shell, window, false, 0, None);
    assert_eq!(briefing_height(window), None);
    let step = |window: &mut gpui::VisualTestContext| {
        window
            .executor()
            .advance_clock(std::time::Duration::from_millis(16));
        briefing_height(window)
    };

    show_briefing(&shell, window, AwayBriefingState::Available);
    let mut grown = 0.;
    for _ in 0..4 {
        grown = step(window).expect("the row is growing in");
    }
    assert!(grown > 0. && grown < 36., "eases in, not at once: {grown}");
    assert!(briefing_icon_width(window) < crate::theme::ICON_SIZE);

    // Hiding it now turns the motion around from where it is instead of jumping.
    show_briefing(&shell, window, AwayBriefingState::Hidden);
    let turned = briefing_height(window).expect("still leaving");
    assert!((turned - grown).abs() < 6., "{grown} then {turned}");
    let mut last = turned;
    // A reversal from a third of the way out is short, so only the first steps are still visible.
    for _ in 0..2 {
        let height = step(window).expect("still leaving");
        assert!(
            height <= last,
            "shrinks while leaving: {last} then {height}"
        );
        last = height;
    }

    show_briefing(&shell, window, AwayBriefingState::Available);
    window
        .executor()
        .advance_clock(std::time::Duration::from_secs(1));
    assert_eq!(briefing_height(window), Some(36.));
    assert_eq!(briefing_icon_width(window), crate::theme::ICON_SIZE);
    show_briefing(&shell, window, AwayBriefingState::Hidden);
    window
        .executor()
        .advance_clock(std::time::Duration::from_secs(1));
    assert_eq!(briefing_height(window), None, "gone once it has left");
}

#[gpui::test]
async fn briefing_row_keeps_its_height_and_only_fades_with_reduce_motion(
    cx: &mut gpui::TestAppContext,
) {
    cx.update(|cx| {
        crate::theme::init_test_app(cx);
        cx.set_global(KeymapState::default());
        cx.set_reduce_motion(true);
    });
    let (shell, window, _shell_root) = mount_roster_shell(cx).await;
    window.simulate_resize(size(px(1280.), px(800.)));
    prepare_sidebar(&shell, window, false, 0, None);
    show_briefing(&shell, window, AwayBriefingState::Available);
    assert_eq!(
        briefing_height(window),
        Some(36.),
        "it takes its height at once and fades in"
    );
    assert_eq!(briefing_icon_width(window), crate::theme::ICON_SIZE);
    window
        .executor()
        .advance_clock(std::time::Duration::from_secs(1));
    show_briefing(&shell, window, AwayBriefingState::Hidden);
    assert_eq!(
        briefing_height(window),
        Some(36.),
        "it fades out in place instead of shrinking"
    );
    window
        .executor()
        .advance_clock(std::time::Duration::from_secs(1));
    assert_eq!(briefing_height(window), None);
}
