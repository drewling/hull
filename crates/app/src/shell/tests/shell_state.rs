use super::*;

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
fn disconnected_banner_visibility_follows_runtime_state() {
    assert!(disconnected_banner_visible(&fixture_snapshot(
        AppScreen::Disconnected
    )));
    assert!(!disconnected_banner_visible(&fixture_snapshot(
        AppScreen::Populated
    )));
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
