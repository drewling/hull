use super::*;
use crate::{
    away::footer::{AwayBriefingState, AwayFooterState, AwayFooterStatus},
    decisions::InboxCountState,
    sidebar::{Active, SeatList, SidebarProps, WideFocus},
    view_model::{CaptureState, fixture_snapshot},
};
use gpui::{FocusHandle, size};

fn fixture(window: &mut Window, cx: &mut Context<AppShell>) -> AppShell {
    let launch = crate::launch::AppLaunch {
        data_dir: Some(tempfile::tempdir().unwrap().keep()),
        shell_path: None,
        inherited_shell_environment: Vec::new(),
        fixture: Some(fixture_snapshot(CaptureState::Populated)),
    };
    AppShell::new(window, cx, launch)
}

fn prepare_rail(shell: &gpui::Entity<AppShell>, window: &mut gpui::VisualTestContext, width: f32) {
    window.update(|window, cx| {
        let app_shell = shell.read(cx);
        let roster_focus = app_shell.overlay_focus_handle.clone();
        let seats = app_shell.snapshot.seats.clone();
        let props = SidebarProps {
            project_name: "Atlas".to_owned(),
            selected_project: None,
            active: Active::HullChat,
            selected_seat: None,
            rail_index: 0,
            keyboard_navigation: false,
            narrow_detail_focus: false,
            overlay: false,
            collapsed: width >= 960.,
            wide_focus: WideFocus::Other,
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
            appearance: None,
            increase_contrast: false,
            switcher_active: false,
        };
        shell.update(cx, |shell, cx| {
            shell.destination = AppDestination::HullConversation;
            shell.ui.roster.wide_sidebar_visibility = WideSidebarVisibility::Hidden;
            shell.ui.roster.sidebar_overlay = false;
            shell.main_content_focus.clone().focus(window, cx);
        });
        let sidebar = shell.read(cx).sidebar.clone();
        sidebar.update(cx, |sidebar, _cx| sidebar.set_props(props));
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

    window.update(|window, cx| inbox_focus.focus(window, cx));
    window.simulate_keystrokes("enter");
    assert_eq!(
        window.update(|_, cx| shell.read(cx).destination),
        AppDestination::Inbox,
        "Enter must activate the Inbox rail item",
    );
}

fn tab_reaches_rail_at_width(cx: &mut gpui::TestAppContext, width: f32) {
    let (shell, window) = cx.add_window_view(fixture);
    window.simulate_resize(size(px(width), px(800.)));
    prepare_rail(&shell, window, width);
    let (stops, seat_stops) = rail_tab_stops(&shell, window, width);
    assert_rail_actions(&shell, window, &stops, &seat_stops);
}

fn escape_returns_focus_from_expanded_sidebar_row(
    cx: &mut gpui::TestAppContext,
    destination: AppDestination,
) {
    let (shell, window) = cx.add_window_view(fixture);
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

fn narrow_overlay_escape_closes_and_returns_focus_to_toggle(cx: &mut gpui::TestAppContext) {
    let (shell, window) = cx.add_window_view(fixture);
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

fn up_down_roves_rail(cx: &mut gpui::TestAppContext) {
    let (shell, window) = cx.add_window_view(fixture);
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
fn rail_tab_activation_escape_and_roving_work(cx: &mut gpui::TestAppContext) {
    cx.update(|cx| {
        crate::theme::init_test_app(cx);
        cx.set_global(KeymapState::default());
    });

    tab_reaches_rail_at_width(cx, 760.);
    tab_reaches_rail_at_width(cx, 1280.);
    escape_returns_focus_from_expanded_sidebar_row(cx, AppDestination::HullConversation);
    escape_returns_focus_from_expanded_sidebar_row(cx, AppDestination::ProjectHome);
    narrow_overlay_escape_closes_and_returns_focus_to_toggle(cx);
    up_down_roves_rail(cx);
}

fn down_roves_hull_chat_rail(cx: &mut gpui::TestAppContext) {
    let (shell, window) = cx.add_window_view(fixture);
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
fn hull_chat_rail_down_roves_from_a_focused_first_seat(cx: &mut gpui::TestAppContext) {
    cx.update(|cx| {
        crate::theme::init_test_app(cx);
        cx.set_global(KeymapState::default());
    });

    down_roves_hull_chat_rail(cx);
}

#[gpui::test]
fn hull_chat_rail_up_roves_from_a_focused_second_seat_with_stale_index(
    cx: &mut gpui::TestAppContext,
) {
    cx.update(|cx| {
        crate::theme::init_test_app(cx);
        cx.set_global(KeymapState::default());
    });
    let (shell, window) = cx.add_window_view(fixture);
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
fn hull_chat_down_roves_from_the_focused_seat_not_a_stale_rail_index(
    cx: &mut gpui::TestAppContext,
) {
    cx.update(|cx| {
        crate::theme::init_test_app(cx);
        cx.set_global(KeymapState::default());
    });
    let (shell, window) = cx.add_window_view(fixture);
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
fn hull_chat_down_at_last_seat_does_not_leave_the_rail(cx: &mut gpui::TestAppContext) {
    cx.update(|cx| {
        crate::theme::init_test_app(cx);
        cx.set_global(KeymapState::default());
    });
    let (shell, window) = cx.add_window_view(fixture);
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
fn hull_chat_nonseat_rail_focus_does_not_roam_seats(cx: &mut gpui::TestAppContext) {
    cx.update(|cx| {
        crate::theme::init_test_app(cx);
        cx.set_global(KeymapState::default());
    });
    let (shell, window) = cx.add_window_view(fixture);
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
