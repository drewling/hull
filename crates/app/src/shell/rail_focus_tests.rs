use super::*;
use crate::{
    away::footer::{AwayBriefingState, AwayFooterState, AwayFooterStatus},
    decisions::InboxCountState,
    shell::chrome_tests::{mount_roster_shell, mount_roster_shell_at},
    sidebar::{Active, SeatList, SidebarEvent, SidebarProps, WideFocus},
};
use gpui::{FocusHandle, size};

#[gpui::test]
fn archive_failure_toast_retries_current_intent_and_dismisses(test_cx: &mut gpui::TestAppContext) {
    use crate::toast_stack::ToastWindowExt as _;
    use std::time::Duration;
    let clock = test_cx.executor();
    clock.allow_parking();
    let root = tempfile::tempdir().unwrap();
    let script = super::startup_tests::controlled_shell(root.path(), "exec /bin/sh -c \"$3\"");
    test_cx.update(|cx| {
        crate::theme::init_test_app(cx);
        cx.set_global(KeymapState::default());
    });
    let launch = super::startup_tests::scratch_launch(root.path(), &script);
    let (shell, window) = super::startup_tests::mount_shell_with_toasts(test_cx, launch);
    let project = hull_core::ProjectId::new();
    let first = window.update(|window, cx| {
        shell.update(cx, |shell, cx| {
            shell.runtime_host = None;
            shell.runtime_data = None;
            let sidebar = shell.sidebar.clone();
            let event = SidebarEvent::ArchiveProject {
                id: project,
                archived: true,
                expected: None,
                keyboard: false,
                owner: shell.sidebar_toggle_focus.clone(),
            };
            shell.on_sidebar_event(&sidebar, &event, window, cx);
            shell.archive_retry.clone().unwrap()
        })
    });
    clock.advance_clock(Duration::from_secs(1));
    window.run_until_parked();
    assert!((0..32).any(|_| {
        window.simulate_keystrokes("tab");
        window.update(|window, cx| {
            window.draw(cx).clear(cx);
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item.label() == Some("Retry") && item.focused() == Some(true))
        })
    }));
    let keystroke = gpui::Keystroke::parse("space").unwrap();
    window.simulate_event(gpui::KeyDownEvent {
        keystroke: keystroke.clone(),
        is_held: false,
        prefer_character_input: false,
    });
    window.simulate_event(gpui::KeyUpEvent { keystroke });
    window.update(|window, cx| {
        let view = shell.read(cx);
        let retry = view.archive_retry.as_ref().unwrap();
        assert!(!std::rc::Rc::ptr_eq(&first, retry));
        assert_eq!(retry.project, project);
        assert!(retry.archived);
        assert_eq!(retry.expected, None);
        assert!(view.sidebar_toggle_focus.is_focused(window));
        assert_eq!(window.toasts(cx).len(), 1);
        window.draw(cx).clear(cx);
    });
    let bounds = window.update(|window, _| {
        gpui_kit::base::test_support::snapshots(window)
            .iter()
            .find(|item| item.label() == Some("Retry"))
            .unwrap()
            .bounds()
    });
    window.simulate_click(bounds.center(), gpui::Modifiers::default());
    window.update(|window, cx| window.draw(cx).clear(cx));
    let dismiss = window.update(|window, _| {
        gpui_kit::base::test_support::snapshots(window)
            .iter()
            .find(|item| item.label() == Some("Dismiss"))
            .unwrap()
            .bounds()
    });
    window.simulate_click(dismiss.center(), gpui::Modifiers::default());
    window.update(|_, cx| {
        assert!(shell.read(cx).archive_retry.is_none());
        assert!(!shell.read(cx).archive_retry_visible);
    });
}

#[gpui::test]
async fn rail_seats_have_space_between_focusable_rows(cx: &mut gpui::TestAppContext) {
    cx.update(|cx| {
        crate::theme::init_test_app(cx);
        cx.set_global(KeymapState::default());
    });
    let (shell, window, _shell_root) = mount_roster_shell(cx).await;
    window.simulate_resize(size(px(1280.), px(800.)));
    prepare_sidebar(&shell, window, true, 0, None);
    let (_, seats) = rail_tab_stops(&shell, window, 1280.);
    let mut previous = None;
    for seat in seats.iter().take(3) {
        window.update(|window, cx| {
            seat.focus(window, cx);
            window.draw(cx).clear(cx);
        });
        let bounds = window
            .debug_bounds("focused-rail-seat")
            .expect("focused rail seat");
        if let Some(bottom) = previous {
            assert_eq!(bounds.origin.y - bottom, px(crate::theme::spacing::XXS));
        }
        previous = Some(bounds.origin.y + bounds.size.height);
    }
}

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
            sidebar.set_props(props);
            cx.notify();
        });
        window.draw(cx).clear(cx);
    });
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

fn assert_rail_actions(
    shell: &gpui::Entity<AppShell>,
    window: &mut gpui::VisualTestContext,
    width: f32,
    stops: &[FocusHandle],
    seat_stops: &[FocusHandle],
) {
    let first_seat_focus = seat_stops[0].clone();
    window.update(|window, cx| first_seat_focus.focus(window, cx));
    window.simulate_keystrokes("space");
    assert_eq!(
        window.update(|_, cx| shell.read(cx).destination),
        AppDestination::Seats,
        "Space must activate a seat rail item",
    );
    window.update(|window, cx| {
        shell.update(cx, |shell, cx| {
            shell.destination = AppDestination::HullConversation;
            shell.ui.roster.wide_sidebar_visibility = WideSidebarVisibility::Hidden;
            shell.ui.roster.sidebar_overlay = false;
            shell.main_content_focus.clone().focus(window, cx);
            cx.notify();
        });
        window.draw(cx).clear(cx);
    });

    let toggle_focus = window.update(|_, cx| shell.read(cx).sidebar_toggle_focus.clone());
    window.update(|window, cx| toggle_focus.focus(window, cx));
    window.simulate_keystrokes("escape");
    assert!(window.update(|window, cx| shell.read(cx).main_content_focus.is_focused(window)));

    let inbox_focus = stops[1].clone();
    window.update(|window, cx| inbox_focus.focus(window, cx));
    window.simulate_keystrokes("escape");
    assert!(window.update(|window, cx| shell.read(cx).main_content_focus.is_focused(window)));

    let settings_focus = stops[stops.len() - 1].clone();
    window.update(|window, cx| settings_focus.focus(window, cx));
    window.simulate_keystrokes("space");
    assert_eq!(
        window.update(|_, cx| shell.read(cx).destination),
        AppDestination::Settings,
        "Space must activate the Settings rail item",
    );

    let inbox_focus = if let Some(back) = window.debug_bounds("settings-back") {
        window.simulate_click(back.center(), gpui::Modifiers::default());
        window.update(|window, cx| window.draw(cx).clear(cx));
        assert_eq!(
            window.update(|_, cx| shell.read(cx).destination),
            AppDestination::HullConversation,
            "Back to Hull must restore the prior context",
        );
        prepare_sidebar(shell, window, width >= 960., 0, None);
        let (current_stops, _) = rail_tab_stops(shell, window, width);
        current_stops[1].clone()
    } else {
        inbox_focus
    };
    window.update(|window, cx| inbox_focus.focus(window, cx));
    window.simulate_keystrokes("enter");
    assert_eq!(
        window.update(|_, cx| shell.read(cx).destination),
        AppDestination::Inbox,
        "Enter must activate the Inbox rail item",
    );
}

async fn tab_reaches_rail_at_width(
    cx: &mut gpui::TestAppContext,
    root: &std::path::Path,
    width: f32,
) {
    let (shell, window) = mount_roster_shell_at(cx, root).await;
    window.simulate_resize(size(px(width), px(800.)));
    prepare_rail(&shell, window, width);
    let (stops, seat_stops) = rail_tab_stops(&shell, window, width);
    assert_rail_actions(&shell, window, width, &stops, &seat_stops);
}

async fn escape_returns_focus_from_expanded_sidebar_row(
    cx: &mut gpui::TestAppContext,
    root: &std::path::Path,
    destination: AppDestination,
) {
    let (shell, window) = mount_roster_shell_at(cx, root).await;
    window.simulate_resize(size(px(1280.), px(800.)));
    window.update(|window, cx| {
        shell.update(cx, |shell, cx| {
            shell.destination = destination;
            shell.ui.roster.wide_sidebar_visibility = WideSidebarVisibility::Visible;
            shell.ui.roster.sidebar_overlay = false;
            shell.main_content_focus.clone().focus(window, cx);
            cx.notify();
        });
        window.draw(cx).clear(cx);
    });

    let mut row_focused = false;
    for _ in 0..80 {
        window.simulate_keystrokes("tab");
        let (inside_sidebar, root_focused) = window.update(|window, cx| {
            window.draw(cx).clear(cx);
            let shell = shell.read(cx);
            (
                shell.sidebar_region_focus.contains_focused(window, cx),
                shell.sidebar_region_focus.is_focused(window),
            )
        });
        if inside_sidebar && !root_focused {
            row_focused = true;
            break;
        }
    }
    assert!(row_focused, "Tab must reach an expanded sidebar row");
    window.simulate_keystrokes("escape");
    assert!(window.update(|window, cx| shell.read(cx).main_content_focus.is_focused(window)));
}

async fn narrow_overlay_escape_closes_and_returns_focus_to_toggle(
    cx: &mut gpui::TestAppContext,
    root: &std::path::Path,
) {
    let (shell, window) = mount_roster_shell_at(cx, root).await;
    window.simulate_resize(size(px(760.), px(800.)));
    window.update(|window, cx| {
        shell.update(cx, |shell, cx| {
            shell.destination = AppDestination::HullConversation;
            shell.ui.roster.wide_sidebar_visibility = WideSidebarVisibility::Hidden;
            shell.ui.roster.sidebar_overlay = false;
            shell.main_content_focus.clone().focus(window, cx);
            cx.notify();
        });
        window.draw(cx).clear(cx);
    });
    let toggle = window
        .debug_bounds("sidebar-toggle")
        .expect("sidebar toggle");
    window.simulate_click(toggle.center(), gpui::Modifiers::default());
    window.update(|window, cx| {
        assert!(shell.read(cx).ui.roster.sidebar_overlay);
        shell
            .read(cx)
            .overlay_focus_handle
            .clone()
            .focus(window, cx);
        window.draw(cx).clear(cx);
    });
    window.simulate_keystrokes("escape");
    window.update(|window, cx| {
        assert!(!shell.read(cx).ui.roster.sidebar_overlay);
        assert!(shell.read(cx).sidebar_toggle_focus.is_focused(window));
    });
}

async fn up_down_roves_rail(cx: &mut gpui::TestAppContext, root: &std::path::Path) {
    let (shell, window) = mount_roster_shell_at(cx, root).await;
    window.simulate_resize(size(px(760.), px(800.)));
    window.update(|window, cx| {
        shell.update(cx, |shell, cx| {
            shell.destination = AppDestination::ProjectHome;
            shell.ui.roster.wide_sidebar_visibility = WideSidebarVisibility::Hidden;
            shell.ui.roster.sidebar_overlay = false;
            shell.rail_index = 0;
            shell.main_content_focus.clone().focus(window, cx);
            cx.notify();
        });
        window.draw(cx).clear(cx);
    });

    window.simulate_keystrokes("down");
    assert_eq!(window.update(|_, cx| shell.read(cx).rail_index), 1);
    window.simulate_keystrokes("up");
    assert_eq!(window.update(|_, cx| shell.read(cx).rail_index), 0);
}

#[gpui::test]
async fn narrow_arrow_roving_moves_focus_from_seat_detail_to_inline_rail(
    cx: &mut gpui::TestAppContext,
) {
    cx.update(|cx| {
        crate::theme::init_test_app(cx);
        cx.set_global(KeymapState::default());
    });
    let (shell, window, _shell_root) = mount_roster_shell(cx).await;
    window.simulate_resize(size(px(760.), px(800.)));
    let seat_count = window.update(|_, cx| shell.read(cx).snapshot.seats.len());
    assert!(seat_count > 1, "fixture needs adjacent seats");

    window.update(|window, cx| {
        shell.update(cx, |shell, cx| {
            shell.destination = AppDestination::Seats;
            shell.selected_index = Some(1);
            shell.rail_index = 1;
            shell.ui.roster.keyboard_navigation_active = false;
            shell.ui.roster.narrow_detail_focus_active = false;
            shell.ui.roster.sidebar_overlay = false;
            shell.main_content_focus.clone().focus(window, cx);
            cx.notify();
        });
        window.draw(cx).clear(cx);
    });
    assert!(window.update(|window, cx| {
        shell
            .read(cx)
            .main_content_focus
            .contains_focused(window, cx)
    }));

    window.simulate_keystrokes("up");
    window.update(|window, cx| window.draw(cx).clear(cx));
    let focus_state = window.update(|window, cx| {
        let shell = shell.read(cx);
        (
            shell.rail_index,
            shell.selected_index,
            shell.ui.roster.keyboard_navigation_active,
            shell.main_content_focus.contains_focused(window, cx),
            shell.overlay_focus_handle.is_focused(window),
        )
    });
    assert_eq!(focus_state, (0, Some(1), true, false, true));

    window.simulate_keystrokes("enter");
    window.update(|window, cx| window.draw(cx).clear(cx));
    assert_eq!(
        window.update(|_, cx| shell.read(cx).selected_index),
        Some(0)
    );
}

#[gpui::test]
async fn rail_tab_activation_escape_and_roving_work(cx: &mut gpui::TestAppContext) {
    cx.update(|cx| {
        crate::theme::init_test_app(cx);
        cx.bind_keys(super::overlay_bindings());
        cx.set_global(KeymapState::default());
    });

    let root = tempfile::tempdir().unwrap();
    tab_reaches_rail_at_width(cx, root.path(), 760.).await;
    tab_reaches_rail_at_width(cx, root.path(), 1280.).await;
    escape_returns_focus_from_expanded_sidebar_row(
        cx,
        root.path(),
        AppDestination::HullConversation,
    )
    .await;
    escape_returns_focus_from_expanded_sidebar_row(cx, root.path(), AppDestination::ProjectHome)
        .await;
    narrow_overlay_escape_closes_and_returns_focus_to_toggle(cx, root.path()).await;
    up_down_roves_rail(cx, root.path()).await;
}

async fn down_roves_hull_chat_rail(cx: &mut gpui::TestAppContext) {
    let (shell, window, _shell_root) = mount_roster_shell(cx).await;
    window.simulate_resize(size(px(1280.), px(800.)));
    prepare_rail(&shell, window, 1280.);
    let (_, seat_stops) = rail_tab_stops(&shell, window, 1280.);
    let first_seat = seat_stops[0].clone();
    let second_seat = seat_stops[1].clone();
    window.update(|window, cx| {
        shell.update(cx, |shell, cx| {
            shell.rail_index = 0;
            shell.destination = AppDestination::HullConversation;
            cx.notify();
        });
        first_seat.focus(window, cx);
        window.draw(cx).clear(cx);
    });
    assert!(window.update(|window, _| first_seat.is_focused(window)));

    window.simulate_keystrokes("down");
    window.update(|window, cx| window.draw(cx).clear(cx));
    assert!(window.update(|window, _| second_seat.is_focused(window)));
    let focus_state = window.update(|window, cx| {
        (
            shell.read(cx).rail_index,
            first_seat.is_focused(window),
            second_seat.is_focused(window),
        )
    });
    assert_eq!(focus_state, (1, false, true));
}

#[gpui::test]
async fn hull_chat_rail_down_roves_from_a_focused_first_seat(cx: &mut gpui::TestAppContext) {
    cx.update(|cx| {
        crate::theme::init_test_app(cx);
        cx.set_global(KeymapState::default());
    });

    down_roves_hull_chat_rail(cx).await;
}

#[gpui::test]
async fn hull_chat_rail_up_roves_from_a_focused_second_seat_with_stale_index(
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
    let first_seat = seat_stops[0].clone();
    let second_seat = seat_stops[1].clone();
    window.update(|window, cx| {
        shell.update(cx, |shell, cx| {
            shell.rail_index = 0;
            shell.destination = AppDestination::HullConversation;
            cx.notify();
        });
        second_seat.focus(window, cx);
        window.draw(cx).clear(cx);
    });

    window.simulate_keystrokes("up");
    window.update(|window, cx| window.draw(cx).clear(cx));
    let focus_state = window.update(|window, cx| {
        (
            shell.read(cx).rail_index,
            first_seat.is_focused(window),
            second_seat.is_focused(window),
        )
    });
    assert_eq!(focus_state, (0, true, false));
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

#[gpui::test]
async fn hull_chat_down_at_last_seat_does_not_leave_the_rail(cx: &mut gpui::TestAppContext) {
    cx.update(|cx| {
        crate::theme::init_test_app(cx);
        cx.set_global(KeymapState::default());
    });
    let (shell, window, _shell_root) = mount_roster_shell(cx).await;
    window.simulate_resize(size(px(1280.), px(800.)));
    prepare_rail(&shell, window, 1280.);
    let (_, seat_stops) = rail_tab_stops(&shell, window, 1280.);
    let last_index = seat_stops.len().saturating_sub(1);
    let last_seat = seat_stops.last().expect("fixture has rail seats").clone();
    window.update(|window, cx| {
        shell.update(cx, |shell, cx| {
            shell.rail_index = 0;
            shell.destination = AppDestination::HullConversation;
            cx.notify();
        });
        last_seat.focus(window, cx);
        window.draw(cx).clear(cx);
    });

    window.simulate_keystrokes("down");
    window.update(|window, cx| window.draw(cx).clear(cx));
    assert!(window.update(|window, _| last_seat.is_focused(window)));
    assert_eq!(window.update(|_, cx| shell.read(cx).rail_index), last_index);
}

#[gpui::test]
async fn hull_chat_nonseat_rail_focus_does_not_roam_seats(cx: &mut gpui::TestAppContext) {
    cx.update(|cx| {
        crate::theme::init_test_app(cx);
        cx.set_global(KeymapState::default());
    });
    let (shell, window, _shell_root) = mount_roster_shell(cx).await;
    window.simulate_resize(size(px(1280.), px(800.)));
    prepare_rail(&shell, window, 1280.);
    let (rail_stops, _) = rail_tab_stops(&shell, window, 1280.);
    let chat_focus = rail_stops[0].clone();
    window.update(|window, cx| {
        shell.update(cx, |shell, cx| {
            shell.rail_index = 0;
            shell.destination = AppDestination::HullConversation;
            cx.notify();
        });
        chat_focus.focus(window, cx);
        window.draw(cx).clear(cx);
    });

    window.simulate_keystrokes("down");
    window.update(|window, cx| window.draw(cx).clear(cx));
    assert!(window.update(|window, _| chat_focus.is_focused(window)));
    assert_eq!(window.update(|_, cx| shell.read(cx).rail_index), 0);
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

#[gpui::test]
async fn lookalike_seat_labels_open_the_selected_seat_id(cx: &mut gpui::TestAppContext) {
    cx.executor().allow_parking();
    let root = tempfile::tempdir().unwrap();
    let (host, _, seats) = stored_rail_project(
        root.path(),
        hull_core::ProjectId::new(),
        "Names",
        &["A\nB", "A\\nB"],
    );
    let first = seats.first().unwrap();
    let second = seats.get(1).unwrap();
    assert_eq!(first.display_name, second.display_name);
    assert_ne!(first.seat, second.seat);
    let (project, first_id, second_id) = (first.project, first.seat, second.seat);
    cx.update(|cx| {
        crate::theme::init_test_app(cx);
        cx.set_global(KeymapState::default());
        cx.set_global(RuntimeHostGlobal(std::sync::Arc::new(host)));
    });
    let shell_path = super::startup_tests::controlled_shell(root.path(), "exec /bin/sh -c \"$3\"");
    let launch = super::startup_tests::scratch_launch(&root.path().join("data"), &shell_path);
    let (shell, window) = cx.add_window_view(|window, cx| AppShell::new(window, cx, launch));
    window.simulate_resize(size(px(1280.), px(800.)));
    window
        .condition(&shell, |shell, _| {
            shell.runtime_host.is_some() && shell.destination_restore_finished
        })
        .await;
    window.update(|_, cx| {
        shell.update(cx, |shell, cx| {
            shell.ui.roster.wide_sidebar_visibility = WideSidebarVisibility::Visible;
            shell.switch_project(project, "Names".into(), false, cx);
        })
    });
    window
        .condition(&shell, |shell, _| {
            let seats = &shell.snapshot.seats;
            seats.iter().any(|seat| seat.seat == first_id)
                && seats.iter().any(|seat| seat.seat == second_id)
        })
        .await;
    for expected in [first_id, second_id] {
        let index = window.update(|window, cx| {
            window.draw(cx).clear(cx);
            shell
                .read(cx)
                .snapshot
                .seats
                .iter()
                .position(|seat| seat.seat == expected)
                .unwrap()
        });
        let selector: &'static str = Box::leak(format!("sidebar-seat-{index}").into_boxed_str());
        let row = window
            .debug_bounds(selector)
            .unwrap_or_else(|| panic!("seat row {index} visible"));
        window.simulate_click(row.center(), gpui::Modifiers::default());
        let selected = window.update(|_, cx| {
            let shell = shell.read(cx);
            shell
                .selected_index
                .and_then(|selected| shell.snapshot.seats.get(selected))
                .map(|seat| seat.seat)
        });
        assert_eq!(selected, Some(expected));
    }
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

#[gpui::test]
async fn a_long_roster_scrolls_and_keeps_footer_inside_the_window(cx: &mut gpui::TestAppContext) {
    let (_shell, window, _shell_root, _root, _host) = long_roster_window(cx).await;
    let footer = window
        .debug_bounds("sidebar-footer")
        .expect("expanded footer is laid out");
    assert!(
        footer.bottom() <= px(600.),
        "Away and Settings were pushed below the window: {footer:?}"
    );
    let first_seat = window
        .debug_bounds("sidebar-seat-label")
        .expect("first seat");
    window.update(|window, cx| {
        let wheel = gpui::ScrollWheelEvent {
            position: gpui::point(px(100.), px(300.)),
            delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.), px(-400.))),
            ..Default::default()
        };
        window.dispatch_event(gpui::InputEvent::to_platform_input(wheel), cx);
        window.draw(cx).clear(cx);
    });
    let scrolled = window
        .debug_bounds("sidebar-seat-label")
        .expect("seat label");
    assert!(
        scrolled.top() < first_seat.top(),
        "the wheel must move the seat list: {first_seat:?} then {scrolled:?}"
    );
    assert!(
        window
            .debug_bounds("sidebar-footer")
            .expect("Away and Settings footer")
            .bottom()
            <= px(600.)
    );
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
        let wheel = gpui::ScrollWheelEvent {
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
async fn a_replaced_roster_with_the_same_focused_index_scrolls_to_its_focused_seat(
    cx: &mut gpui::TestAppContext,
) {
    let (shell, window, _shell_root, _root, _host) = long_roster_window(cx).await;
    prepare_sidebar(&shell, window, false, 40, Some(30));
    draw(window);
    wheel_to_top(window);
    assert!(
        !seat_visible(window, 30),
        "setup: the wheel moved seat 30 out of view"
    );
    // prepare_sidebar mints fresh seat ids, so this is a different roster at the same index.
    prepare_sidebar(&shell, window, false, 40, Some(30));
    draw(window);
    assert!(
        seat_visible(window, 30),
        "a new roster's focused seat must be scrolled into view"
    );
}

#[gpui::test]
async fn an_inserted_row_above_the_focused_seat_keeps_it_in_view(cx: &mut gpui::TestAppContext) {
    let (shell, window, _shell_root, _root, _host) = long_roster_window(cx).await;
    let props = window.update(|_, cx| {
        let app = shell.read(cx);
        let seats = with_extra_seats(app.snapshot.seats.clone(), 40);
        let project = seats[0].project;
        sidebar_props(
            app.overlay_focus_handle.clone(),
            seats,
            Some(project),
            false,
            Some(30),
        )
    });
    let apply = |window: &mut gpui::VisualTestContext, props: SidebarProps| {
        window.update(|_, cx| {
            let sidebar = shell.read(cx).sidebar.clone();
            sidebar.update(cx, |sidebar, cx| {
                sidebar.set_props(props);
                cx.notify();
            });
        });
        draw(window);
    };
    apply(window, props.clone());
    assert!(
        seat_visible(window, 30),
        "setup: focused seat 30 is in view"
    );
    // A root-issue row appears above the seats, so the same focused seat moves down by one row.
    let mut shifted = props;
    shifted.root_issue = Some(("Project folder is missing", "Choose a folder"));
    apply(window, shifted);
    assert!(
        seat_visible(window, 30),
        "the focused seat must stay in view when a row is inserted above it"
    );
}

#[gpui::test]
async fn a_removed_row_above_the_focused_seat_keeps_it_in_view(cx: &mut gpui::TestAppContext) {
    let (shell, window, _shell_root, _root, _host) = long_roster_window(cx).await;
    let props = window.update(|_, cx| {
        let app = shell.read(cx);
        let seats = with_extra_seats(app.snapshot.seats.clone(), 40);
        let project = seats[0].project;
        let mut props = sidebar_props(
            app.overlay_focus_handle.clone(),
            seats,
            Some(project),
            false,
            Some(30),
        );
        props.root_issue = Some(("Project folder is missing", "Choose a folder"));
        props
    });
    let apply = |window: &mut gpui::VisualTestContext, props: SidebarProps| {
        window.update(|_, cx| {
            let sidebar = shell.read(cx).sidebar.clone();
            sidebar.update(cx, |sidebar, cx| {
                sidebar.set_props(props);
                cx.notify();
            });
        });
        draw(window);
    };
    apply(window, props.clone());
    assert!(
        seat_visible(window, 30),
        "setup: focused seat 30 is in view"
    );
    let mut fixed = props;
    fixed.root_issue = None;
    apply(window, fixed);
    assert!(
        seat_visible(window, 30),
        "the focused seat must stay in view when a row above it goes away"
    );
}

#[gpui::test]
async fn a_shorter_window_keeps_the_focused_seat_in_view(cx: &mut gpui::TestAppContext) {
    let (shell, window, _shell_root, _root, _host) = long_roster_window(cx).await;
    prepare_sidebar(&shell, window, false, 40, Some(30));
    draw(window);
    assert!(
        seat_visible(window, 30),
        "setup: focused seat 30 is in view"
    );
    // A plain resize and one draw: no extra sidebar notification and no second frame.
    window.simulate_resize(size(px(1280.), px(450.)));
    window.update(|window, cx| window.draw(cx).clear(cx));
    assert!(
        seat_visible(window, 30),
        "the focused seat must stay in view when the window gets shorter"
    );
}
