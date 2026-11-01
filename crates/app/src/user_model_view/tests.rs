use super::interaction::{
    BeliefEscapeTarget, CorrectionKeyAction, CorrectionKeyChord, UserModelActivity, belief_escape_target, correction_key_action, model_controls_enabled, model_controls_status,
    model_update_state_reason,
};















#[test]
fn learned_controls_do_not_report_unknown_settings_as_off() {
    assert_eq!(model_controls_status(false, true), Some("Loading…"));
    assert_eq!(model_controls_status(true, true), Some("Loading…"));
    assert_eq!(
        model_controls_status(false, false),
        Some("Status unavailable")
    );
    assert_eq!(model_controls_status(true, false), None);

    assert!(!model_controls_enabled(
        true,
        false,
        true,
        UserModelActivity::Idle
    ));
    assert!(!model_controls_enabled(
        false,
        false,
        true,
        UserModelActivity::Idle
    ));
    assert!(!model_controls_enabled(
        true,
        true,
        false,
        UserModelActivity::Idle
    ));
    assert!(!model_controls_enabled(
        true,
        false,
        false,
        UserModelActivity::Mutating
    ));
    assert!(model_controls_enabled(
        true,
        false,
        false,
        UserModelActivity::Idle
    ));

    assert_eq!(
        model_update_state_reason(false, false, true),
        Some("Retry loading first.")
    );
    assert_eq!(
        model_update_state_reason(true, false, true),
        Some("Retry loading first.")
    );
    assert_eq!(
        model_update_state_reason(false, true, false),
        Some("Loading…")
    );
    assert_eq!(
        model_update_state_reason(false, false, false),
        Some("Status unavailable.")
    );
    assert_eq!(model_update_state_reason(true, false, false), None);
}









#[test]
fn escape_closes_the_most_local_user_model_editor_first() {
    assert_eq!(
        belief_escape_target(true, true),
        BeliefEscapeTarget::Correction
    );
    assert_eq!(
        belief_escape_target(false, true),
        BeliefEscapeTarget::ForgetConfirmation
    );
    assert_eq!(
        belief_escape_target(false, false),
        BeliefEscapeTarget::EvidenceExpansion
    );
}

#[test]
fn correction_key_actions_preserve_escape_and_focus_behavior() {
    assert_eq!(
        correction_key_action("escape", false, CorrectionKeyChord::Plain, false),
        CorrectionKeyAction::Cancel
    );
    assert_eq!(
        correction_key_action("escape", true, CorrectionKeyChord::Plain, true),
        CorrectionKeyAction::Ignore
    );
    assert_eq!(
        correction_key_action("enter", false, CorrectionKeyChord::Plain, true),
        CorrectionKeyAction::Save
    );
    assert_eq!(
        correction_key_action("enter", false, CorrectionKeyChord::Platform, true),
        CorrectionKeyAction::Save
    );
    assert_eq!(
        correction_key_action("enter", false, CorrectionKeyChord::OtherModified, true),
        CorrectionKeyAction::Ignore
    );
    assert_eq!(
        correction_key_action("enter", false, CorrectionKeyChord::Plain, false),
        CorrectionKeyAction::Ignore
    );
}
















