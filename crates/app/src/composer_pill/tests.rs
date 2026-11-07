use super::*;

fn recovery_action_is_visible(notice: &ComposerRecoveryNotice) -> bool {
    !notice.action_label.trim().is_empty() && (notice.busy || !notice.actions.is_empty())
}

#[test]
fn actionless_recovery_notice_does_not_render_a_blank_control() {
    let notice = ComposerRecoveryNotice {
        message: "The run state is unknown.".to_owned(),
        muted_message: true,
        action_label: String::new(),
        actions: Vec::new(),
        busy: false,
    };

    assert!(!recovery_action_is_visible(&notice));

    let busy = ComposerRecoveryNotice {
        action_label: "Working…".to_owned(),
        busy: true,
        ..notice
    };
    assert!(recovery_action_is_visible(&busy));
}

#[test]
fn model_focus_tracks_the_action_available_in_each_chip_state() {
    assert_eq!(
        model_focus_target(
            ModelChipState::Ready,
            true,
            true,
            true,
            UnavailablePickerPolicy::PreferProviderSettings,
        ),
        Some(ModelFocusTarget::Picker)
    );
    assert_eq!(
        model_focus_target(
            ModelChipState::Loading,
            true,
            true,
            true,
            UnavailablePickerPolicy::PreferProviderSettings,
        ),
        None
    );
    assert_eq!(
        model_focus_target(
            ModelChipState::Unavailable,
            true,
            true,
            true,
            UnavailablePickerPolicy::PreferProviderSettings,
        ),
        Some(ModelFocusTarget::ProviderSettings)
    );
    assert_eq!(
        model_focus_target(
            ModelChipState::Unavailable,
            true,
            true,
            false,
            UnavailablePickerPolicy::PreferProviderSettings,
        ),
        Some(ModelFocusTarget::Picker),
        "without provider settings, keep the model picker focus stop"
    );
}

#[test]
fn line_growth_stays_between_three_and_ten_lines() {
    assert_eq!(presentation("", false, false, true, None).lines, 3);
    assert_eq!(
        presentation(&"x".repeat(216), false, false, true, None).lines,
        3
    );
    assert_eq!(
        presentation(&"x".repeat(217), false, false, true, None).lines,
        4
    );
    assert_eq!(
        presentation(&"x".repeat(72 * 12), false, false, true, None).lines,
        10
    );
}

#[test]
fn empty_ask_disables_send_until_work_is_described() {
    let empty = presentation("  ", false, false, true, None);
    assert!(empty.send_disabled);
    assert_eq!(
        empty.send_accessibility_label,
        "Send work unavailable: Write a task to start"
    );

    let filled = presentation("Ship the feature", false, false, true, None);
    assert!(!filled.send_disabled);
    assert_eq!(filled.send_accessibility_label, "Send work");
}

#[test]
fn seats_loading_disables_send_without_an_inline_warning() {
    let state = presentation(
        "Ship the feature",
        false,
        false,
        true,
        Some("Available seats are still loading."),
    );
    assert!(state.send_disabled);
    assert!(
        state
            .send_accessibility_label
            .contains("Available seats are still loading")
    );
}

#[test]
fn sending_state_disables_send_and_announces_progress() {
    let state = presentation("Ship the feature", true, false, true, None);
    assert!(state.send_disabled);
    assert_eq!(state.send_accessibility_label, "Sending work");
}

#[test]
fn missing_send_handler_disables_the_control() {
    let state = presentation("Ship the feature", false, false, false, None);
    assert!(state.send_disabled);
    assert_eq!(state.send_accessibility_label, "Send work unavailable");
}
