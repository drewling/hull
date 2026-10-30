use super::{AwayUiState, has_unseen_return_activity};
use hull_core::{AwayIntervalId, BriefingCursor, EventCursor, PresenceMode, ProjectId};
use hull_runtime::DecisionReadContext;

#[test]
fn only_unseen_activity_opens_after_return() {
    let snapshot = (AwayIntervalId::new(), EventCursor::new(7));
    assert!(has_unseen_return_activity(snapshot, None, true));
    assert!(!has_unseen_return_activity(snapshot, Some(snapshot), true));
    assert!(!has_unseen_return_activity(snapshot, None, false));
}

#[test]
fn away_return_opens_only_a_successful_unseen_briefing() {
    let snapshot = (AwayIntervalId::new(), EventCursor::new(7));
    let mut state = AwayUiState::default();

    state.record_presence_change(PresenceMode::Present, false, 0);
    assert!(!state.finish_return_briefing_load(snapshot, true, false));

    state.record_presence_change(PresenceMode::Present, true, 0);
    assert!(state.finish_return_briefing_load(snapshot, true, false));
    assert!(!state.open_after_return);
    state.seen_snapshot = Some(snapshot);

    state.record_presence_change(PresenceMode::Present, true, 0);
    assert!(!state.finish_return_briefing_load(snapshot, true, false));
    assert!(!state.open_after_return);
}

#[test]
fn empty_return_briefing_does_not_interrupt_navigation() {
    let snapshot = (AwayIntervalId::new(), EventCursor::new(7));
    let mut state = AwayUiState::default();
    state.record_presence_change(PresenceMode::Present, true, 0);

    assert!(!state.finish_return_briefing_load(snapshot, false, false));
    assert!(!state.open_after_return);
}

#[test]
fn newer_away_requests_supersede_stale_results() {
    let mut state = AwayUiState::default();

    let old_policy_request = state.begin_policy_request();
    let new_policy_request = state.begin_policy_request();
    assert!(!state.is_current_policy_request(old_policy_request));
    assert!(state.is_current_policy_request(new_policy_request));

    let old_interval_request = state.begin_returned_interval_request();
    let new_interval_request = state.begin_returned_interval_request();
    assert!(!state.is_current_returned_interval_request(old_interval_request));
    assert!(state.is_current_returned_interval_request(new_interval_request));
    state.returned_interval = super::ReturnedIntervalState::Loading;
    state.invalidate_returned_interval_request();
    assert_eq!(
        state.returned_interval,
        super::ReturnedIntervalState::Unchecked
    );

    let old_page_request = state.begin_briefing_request();
    let new_page_request = state.begin_briefing_request();
    assert!(!state.is_current_briefing_request(old_page_request));
    assert!(state.is_current_briefing_request(new_page_request));
    state.invalidate_briefing_request();
    assert!(!state.is_current_briefing_request(new_page_request));
    assert!(!state.page_loading);
}

#[test]
fn failed_return_or_policy_refresh_clears_one_shot_navigation() {
    let mut state = AwayUiState::default();
    state.record_presence_change(PresenceMode::Present, true, 0);
    state.record_presence_change(PresenceMode::Present, false, 0);
    assert!(!state.open_after_return);

    state.record_presence_change(PresenceMode::Present, true, 0);
    state.clear_return_intent();
    assert!(!state.open_after_return);
}

#[test]
fn navigation_during_presence_request_cannot_open_old_briefing() {
    let snapshot = (AwayIntervalId::new(), EventCursor::new(7));
    let mut state = AwayUiState {
        navigation_generation: 1,
        ..AwayUiState::default()
    };
    state.record_presence_change(PresenceMode::Present, true, 0);

    assert!(!state.finish_return_briefing_load(snapshot, true, false));
    assert!(!state.open_after_return);
}

#[test]
fn navigation_during_returned_interval_lookup_keeps_reopen_data_loading() {
    let mut state = AwayUiState::default();
    let request_id = state.begin_returned_interval_request();
    state.returned_interval = super::ReturnedIntervalState::Loading;

    state.prepare_navigation_change(
        super::AppDestination::ProjectHome,
        super::AppDestination::Settings,
    );

    assert!(state.is_current_returned_interval_request(request_id));
    assert_eq!(
        state.returned_interval,
        super::ReturnedIntervalState::Loading
    );
}

fn visible_away_state(has_error: bool) -> AwayUiState {
    AwayUiState {
        context: DecisionReadContext::for_local_user(vec![ProjectId::new()]).ok(),
        next: Some(BriefingCursor::from_encoded("next".to_owned())),
        snapshot_high_water: Some((AwayIntervalId::new(), EventCursor::new(7))),
        briefing_error: has_error.then(|| "failed to load".to_owned()),
        ..AwayUiState::default()
    }
}

#[test]
fn cached_briefing_is_seen_only_after_its_visible_snapshot_renders() {
    let snapshot = (AwayIntervalId::new(), EventCursor::new(7));
    let state = visible_away_state(false);
    assert!(!super::should_mark_snapshot_seen(
        super::AppDestination::ProjectHome,
        snapshot,
        &state,
    ));
    assert!(super::should_mark_snapshot_seen(
        super::AppDestination::AwayBriefing,
        state.snapshot_high_water.unwrap(),
        &state,
    ));

    let failed = visible_away_state(true);
    assert!(!super::should_mark_snapshot_seen(
        super::AppDestination::AwayBriefing,
        failed.snapshot_high_water.unwrap(),
        &failed,
    ));
}

#[test]
fn dismissing_briefing_restores_the_previous_destination() {
    let mut state = AwayUiState::default();
    state.prepare_navigation_change(
        super::AppDestination::ProjectHome,
        super::AppDestination::AwayBriefing,
    );
    assert!(matches!(
        state.return_destination,
        Some(super::AppDestination::ProjectHome)
    ));

    state.prepare_navigation_change(
        super::AppDestination::AwayBriefing,
        super::AppDestination::ProjectHome,
    );
    assert!(state.return_destination.is_none());
}
