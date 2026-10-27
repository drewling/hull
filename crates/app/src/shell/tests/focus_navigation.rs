use super::*;

#[test]
fn palette_pick_moves_the_roster_focus_ring_to_the_selected_seat() {
    let mut roster = RosterUiState {
        wide_focus_target: Some(WideFocusTarget::ProjectSwitcher),
        ..Default::default()
    };
    let mut rail_index = 2;

    focus_roster_seat(&mut roster, &mut rail_index, 5);

    assert_eq!(rail_index, 5);
    assert!(roster.keyboard_navigation_active);
    assert_eq!(roster.wide_focus_target, Some(WideFocusTarget::Roster));
}

#[test]
fn roster_keyboard_navigation_stays_within_bounds() {
    assert_eq!(super::step_roster_index(0, 3, false), 0);
    assert_eq!(super::step_roster_index(0, 3, true), 1);
    assert_eq!(super::step_roster_index(2, 3, true), 2);
    assert_eq!(super::step_roster_index(2, 3, false), 1);
    assert_eq!(super::step_roster_index(0, 0, true), 0);
}

#[test]
fn focus_ring_follows_keyboard_navigation_not_mouse_input() {
    let mut roster = RosterUiState::default();
    assert_eq!(focus_ring_visibility(&roster, false), (false, false, false));
    assert_eq!(focus_ring_visibility(&roster, true), (false, false, false));

    // Mouse down clears keyboard modality before click handlers run.
    set_keyboard_navigation_active(&mut roster, false);
    roster.wide_focus_target = Some(WideFocusTarget::Roster);
    roster.narrow_detail_focus_active = true;
    assert_eq!(focus_ring_visibility(&roster, false), (false, false, false));
    assert_eq!(focus_ring_visibility(&roster, true), (false, false, false));
    assert!(roster.narrow_detail_focus_active);

    // Arrow navigation opts into visible focus.
    let mut rail_index = 0;
    focus_roster_seat(&mut roster, &mut rail_index, 0);
    assert_eq!(focus_ring_visibility(&roster, false), (false, true, false));

    // A subsequent mouse down hides the ring until the next keyboard action.
    set_keyboard_navigation_active(&mut roster, false);
    assert_eq!(focus_ring_visibility(&roster, false), (false, false, false));
}

#[test]
fn wide_focus_traversal_cycles_project_roster_detail_and_reverses() {
    assert_eq!(
        step_wide_focus_target(None, false, true, true),
        WideFocusTarget::ProjectSwitcher
    );
    assert_eq!(
        step_wide_focus_target(Some(WideFocusTarget::ProjectSwitcher), false, true, true),
        WideFocusTarget::Roster
    );
    assert_eq!(
        step_wide_focus_target(Some(WideFocusTarget::Roster), false, true, true),
        WideFocusTarget::Detail
    );
    assert_eq!(
        step_wide_focus_target(Some(WideFocusTarget::Detail), false, true, true),
        WideFocusTarget::ProjectSwitcher
    );
    assert_eq!(
        step_wide_focus_target(None, true, true, true),
        WideFocusTarget::Detail
    );
    assert_eq!(
        step_wide_focus_target(Some(WideFocusTarget::Detail), true, true, true),
        WideFocusTarget::Roster
    );
    assert_eq!(
        step_wide_focus_target(Some(WideFocusTarget::ProjectSwitcher), true, true, true),
        WideFocusTarget::Detail
    );
}

#[test]
fn wide_detail_focus_uses_the_focused_control_not_a_pane_outline() {
    let roster = RosterUiState {
        keyboard_navigation_active: true,
        wide_focus_target: Some(WideFocusTarget::Detail),
        ..RosterUiState::default()
    };

    assert_eq!(focus_ring_visibility(&roster, false), (false, false, false));
    assert_eq!(focus_ring_visibility(&roster, true), (false, true, false));
}

#[test]
fn wide_tab_then_down_keeps_a_visible_roster_focus_target() {
    let mut roster = RosterUiState::default();
    let mut rail_index = 0;

    roster.wide_focus_target = Some(step_wide_focus_target(None, false, true, true));
    roster.wide_focus_target = Some(step_wide_focus_target(
        roster.wide_focus_target,
        false,
        true,
        true,
    ));
    set_keyboard_navigation_active(&mut roster, true);

    assert_eq!(roster.wide_focus_target, Some(WideFocusTarget::Roster));
    assert!(focus_ring_visibility(&roster, false).1);

    rail_index = step_roster_index(rail_index, 4, true);
    focus_roster_seat(&mut roster, &mut rail_index, 1);

    assert_eq!(rail_index, 1);
    assert!(focus_ring_visibility(&roster, false).1);
    assert!(keyboard_row_is_focused(true, rail_index, rail_index));
}

#[test]
fn wide_down_only_moves_roster_while_focus_is_not_in_detail() {
    assert!(roster_handles_vertical_navigation(
        true,
        WideSidebarVisibility::Visible,
        Some(WideFocusTarget::Roster),
    ));
    assert!(!roster_handles_vertical_navigation(
        true,
        WideSidebarVisibility::Visible,
        Some(WideFocusTarget::Detail),
    ));
    assert!(!roster_handles_vertical_navigation(
        true,
        WideSidebarVisibility::Hidden,
        Some(WideFocusTarget::Roster),
    ));
    assert!(roster_handles_vertical_navigation(
        false,
        WideSidebarVisibility::Visible,
        Some(WideFocusTarget::Detail),
    ));
}

#[test]
fn wide_focus_skips_an_empty_roster_and_launch_has_no_target() {
    assert_eq!(
        step_wide_focus_target(None, false, true, false),
        WideFocusTarget::ProjectSwitcher
    );
    assert_eq!(
        step_wide_focus_target(Some(WideFocusTarget::ProjectSwitcher), false, true, false),
        WideFocusTarget::Detail
    );
    assert_eq!(
        step_wide_focus_target(Some(WideFocusTarget::Detail), false, true, false),
        WideFocusTarget::ProjectSwitcher
    );
    assert_eq!(super::RosterUiState::default().wide_focus_target, None);
}

#[test]
fn wide_focus_skips_hidden_project_switcher_and_roster() {
    assert_eq!(
        step_wide_focus_target(Some(WideFocusTarget::ProjectSwitcher), false, false, false),
        WideFocusTarget::Detail
    );
    assert_eq!(
        step_wide_focus_target(Some(WideFocusTarget::ProjectSwitcher), true, false, false),
        WideFocusTarget::Detail
    );
}

#[test]
fn wide_focus_rings_are_hidden_after_resizing_to_narrow_mode() {
    assert!(wide_focus_target_is_visible(
        false,
        Some(WideFocusTarget::Detail),
        WideFocusTarget::Detail,
    ));
    assert!(!wide_focus_target_is_visible(
        true,
        Some(WideFocusTarget::Detail),
        WideFocusTarget::Detail,
    ));
    assert!(!detail_focus_is_visible(
        true,
        false,
        Some(WideFocusTarget::Detail),
    ));
}

#[test]
fn narrow_roster_tab_focuses_detail_and_shift_tab_returns_to_roster() {
    let mut roster = RosterUiState {
        keyboard_navigation_active: true,
        ..Default::default()
    };

    assert!(move_narrow_focus_for_tab(&mut roster, false, true));

    assert!(roster.keyboard_navigation_active);
    assert!(detail_focus_is_visible(
        true,
        roster.narrow_detail_focus_active,
        roster.wide_focus_target,
    ));
    assert!(move_narrow_focus_for_tab(&mut roster, true, true));

    assert!(roster.keyboard_navigation_active);
    assert!(!detail_focus_is_visible(
        true,
        roster.narrow_detail_focus_active,
        roster.wide_focus_target,
    ));
    assert!(!move_narrow_focus_for_tab(&mut roster, false, false));
}

#[test]
fn narrow_return_focus_enables_detail_shortcuts_without_revealing_stale_wide_ring() {
    let mut roster = RosterUiState::default();
    focus_narrow_detail(&mut roster);

    assert!(detail_focus_is_visible(
        true,
        roster.narrow_detail_focus_active,
        roster.wide_focus_target,
    ));
    assert!(!detail_focus_is_visible(
        true,
        false,
        roster.wide_focus_target,
    ));
}
