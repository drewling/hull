use gpui::{Context, FontWeight, IntoElement, Window, div, prelude::*, px};
use gpui_component::{
    Disableable, IconName, Sizable,
    button::{Button, ButtonVariants},
};
use hull_core::{
    AwayInterval, AwayIntervalId, AwayPolicy, BriefingIncomplete, BriefingItem, BriefingKind,
    EventCursor, PresenceMode,
};
use hull_runtime::DecisionReadContext;

use crate::{
    away_footer::AwayFooterStatus,
    components::{empty_state, empty_state_note, error_state, loading_state, page_title},
    theme::{
        BODY_SIZE, CHAT_COLUMN_MAX_WIDTH, INBOX_DECISION_ROW_HEIGHT, META_SIZE, Theme, spacing,
    },
};

#[cfg(any(test, feature = "offscreen-capture"))]
use super::away_capture::{self, AwayCaptureData, AwayCaptureScenario};
use super::{AppDestination, AppShell};

mod rendering;
mod requests;
#[cfg(test)]
use rendering::briefing_project_destination;

#[derive(Default)]
pub(super) struct AwayUiState {
    policy: Option<AwayPolicy>,
    presence_work: PresenceWorkState,
    status_error: Option<String>,
    interval: Option<AwayInterval>,
    returned_interval: ReturnedIntervalState,
    context: Option<DecisionReadContext>,
    items: Vec<BriefingItem>,
    briefing_incomplete: Option<BriefingIncomplete>,
    page_loading: bool,
    briefing_error: Option<String>,
    open_after_return: bool,
    return_snapshot: Option<(AwayIntervalId, EventCursor)>,
    return_destination: Option<AppDestination>,
    return_focus: Option<gpui::FocusHandle>,
    focus_done_pending: bool,
    #[cfg(test)]
    done_focus: Option<gpui::FocusHandle>,
    snapshot_high_water: Option<(AwayIntervalId, EventCursor)>,
    seen_snapshot: Option<(AwayIntervalId, EventCursor)>,
    navigation_generation: u64,
    host_generation: u64,
    policy_request_id: u64,
    returned_interval_request_id: u64,
    briefing_request_id: u64,
    #[cfg(any(test, feature = "offscreen-capture"))]
    capture_scenario: Option<AwayCaptureScenario>,
    #[cfg(any(test, feature = "offscreen-capture"))]
    capture_project: Option<hull_core::ProjectId>,
    #[cfg(any(test, feature = "offscreen-capture"))]
    capture_interval: Option<AwayInterval>,
}

#[derive(Default, PartialEq, Eq)]
enum PresenceWorkState {
    #[default]
    Idle,
    LoadingPolicy,
    UpdatingPresence,
}

#[derive(Debug, Default, PartialEq, Eq)]
enum ReturnedIntervalState {
    #[default]
    Unchecked,
    Loading,
    Checked,
}

fn has_unseen_return_activity(
    snapshot: (AwayIntervalId, EventCursor),
    seen_snapshot: Option<(AwayIntervalId, EventCursor)>,
    has_activity: bool,
) -> bool {
    has_activity && seen_snapshot != Some(snapshot)
}

fn should_mark_snapshot_seen(
    destination: AppDestination,
    snapshot: (AwayIntervalId, EventCursor),
    away: &AwayUiState,
) -> bool {
    destination == AppDestination::AwayBriefing
        && away.snapshot_high_water == Some(snapshot)
        && away.context.is_some()
        && !away.page_loading
        && away.briefing_error.is_none()
        && away.briefing_incomplete.is_none()
        && !away.items.is_empty()
}

impl AwayUiState {
    #[cfg(test)]
    pub(super) fn done_focus(&self) -> Option<gpui::FocusHandle> {
        self.done_focus.clone()
    }

    fn reset_for_host(&mut self, briefing_open: bool) {
        self.host_generation = self.host_generation.wrapping_add(1);
        self.policy_request_id = self.policy_request_id.wrapping_add(1);
        self.returned_interval_request_id = self.returned_interval_request_id.wrapping_add(1);
        self.briefing_request_id = self.briefing_request_id.wrapping_add(1);
        self.navigation_generation = self.navigation_generation.wrapping_add(1);
        self.policy = None;
        self.presence_work = PresenceWorkState::Idle;
        self.status_error = None;
        self.interval = None;
        self.returned_interval = ReturnedIntervalState::Unchecked;
        self.context = None;
        self.items.clear();
        self.briefing_incomplete = None;
        self.page_loading = false;
        self.briefing_error = None;
        self.open_after_return = false;
        self.return_snapshot = None;
        self.return_destination = None;
        self.return_focus = None;
        self.focus_done_pending = briefing_open;
        self.snapshot_high_water = None;
        self.seen_snapshot = None;
    }

    fn begin_policy_request(&mut self) -> u64 {
        self.policy_request_id = self.policy_request_id.wrapping_add(1);
        self.policy_request_id
    }

    fn begin_returned_interval_request(&mut self) -> u64 {
        self.returned_interval_request_id = self.returned_interval_request_id.wrapping_add(1);
        self.returned_interval_request_id
    }

    fn invalidate_returned_interval_request(&mut self) {
        self.returned_interval_request_id = self.returned_interval_request_id.wrapping_add(1);
        if self.returned_interval == ReturnedIntervalState::Loading {
            self.returned_interval = ReturnedIntervalState::Unchecked;
        }
    }

    fn begin_briefing_request(&mut self) -> u64 {
        self.briefing_request_id = self.briefing_request_id.wrapping_add(1);
        self.page_loading = true;
        self.briefing_request_id
    }

    fn invalidate_briefing_request(&mut self) {
        self.briefing_request_id = self.briefing_request_id.wrapping_add(1);
        self.page_loading = false;
    }

    fn is_current_policy_request(&self, request_id: u64) -> bool {
        self.policy_request_id == request_id
    }

    fn is_current_returned_interval_request(&self, request_id: u64) -> bool {
        self.returned_interval_request_id == request_id
    }

    fn is_current_briefing_request(&self, request_id: u64) -> bool {
        self.briefing_request_id == request_id
    }

    fn clear_return_intent(&mut self) {
        self.open_after_return = false;
        self.return_snapshot = None;
    }

    fn prepare_navigation_change(&mut self, from: AppDestination, to: AppDestination) {
        if from == to {
            return;
        }
        self.navigation_generation = self.navigation_generation.wrapping_add(1);
        if self.page_loading {
            self.invalidate_briefing_request();
        }
        if to == AppDestination::AwayBriefing {
            self.return_destination = Some(from);
            return;
        }

        self.clear_return_intent();
        self.return_destination = None;
        if from == AppDestination::AwayBriefing {
            self.invalidate_briefing_request();
            self.invalidate_returned_interval_request();
        }
    }

    fn record_presence_change(
        &mut self,
        requested_mode: PresenceMode,
        succeeded: bool,
        request_navigation_generation: u64,
        return_snapshot: Option<(AwayIntervalId, EventCursor)>,
    ) {
        self.open_after_return = requested_mode == PresenceMode::Present
            && succeeded
            && return_snapshot.is_some()
            && self.navigation_generation == request_navigation_generation;
        self.return_snapshot = if self.open_after_return {
            return_snapshot
        } else {
            None
        };
    }

    fn matches_return_snapshot(&self, interval: &AwayInterval) -> bool {
        self.return_snapshot.is_none_or(|(id, cursor)| {
            interval.id == id
                && interval
                    .ended
                    .is_some_and(|ended| ended.end_cursor == cursor)
        })
    }

    fn finish_return_briefing_load(
        &mut self,
        snapshot: (AwayIntervalId, EventCursor),
        has_activity: bool,
    ) -> bool {
        if !self.open_after_return {
            return false;
        }
        let should_open = has_unseen_return_activity(snapshot, self.seen_snapshot, has_activity);
        self.open_after_return = false;
        should_open
    }

    fn footer_status(&self) -> AwayFooterStatus {
        if self.presence_work == PresenceWorkState::LoadingPolicy
            || self.policy.is_none() && self.status_error.is_none()
        {
            AwayFooterStatus::Loading
        } else if let Some(policy) = &self.policy {
            match policy.mode {
                PresenceMode::Present => AwayFooterStatus::Present,
                PresenceMode::Away => AwayFooterStatus::Away,
            }
        } else {
            AwayFooterStatus::Unavailable
        }
    }
}

const BRIEFING_LOAD_ERROR: &str = "Could not load what happened while you were away.";

impl AppShell {
    #[cfg(test)]
    pub(super) fn prepare_failed_away_capture_for_test(&mut self) {
        let Some(fixture) = AwayCaptureData::new(AwayCaptureScenario::Failed) else {
            return;
        };
        self.capture_mode = true;
        self.destination = AppDestination::AwayBriefing;
        self.away.return_destination = Some(AppDestination::ProjectHome);
        self.away.returned_interval = ReturnedIntervalState::Checked;
        self.away.capture_scenario = Some(AwayCaptureScenario::Failed);
        self.away.capture_project = Some(fixture.project);
        self.away.capture_interval = Some(fixture.interval);
        self.away.briefing_error = Some(BRIEFING_LOAD_ERROR.to_owned());
        self.away.focus_done_pending = true;
    }

    #[cfg(test)]
    pub(super) fn away_capture_retry_loaded_rows_for_test(&self) -> bool {
        self.away.items.len() == 4 && self.away.briefing_error.is_none()
    }

    #[cfg(test)]
    pub(super) fn away_recovery_state_for_test(
        &self,
    ) -> (Option<AwayIntervalId>, bool, bool, bool, u64) {
        (
            self.away.interval.as_ref().map(|interval| interval.id),
            self.away.briefing_error.is_some(),
            self.away.seen_snapshot.is_some(),
            self.away.page_loading,
            self.away.briefing_request_id,
        )
    }

    #[cfg(feature = "offscreen-capture")]
    pub(super) fn initialize_away_capture(&mut self) {
        if !self.capture_mode {
            return;
        }
        if let Some(scenario) = AwayCaptureScenario::from_env()
            && let Some(fixture) = AwayCaptureData::new(scenario)
        {
            self.destination = AppDestination::AwayBriefing;
            self.away.return_destination = Some(AppDestination::ProjectHome);
            self.away.focus_done_pending = true;
            self.away.capture_scenario = Some(scenario);
            self.away.capture_project = Some(fixture.project);
            self.away.capture_interval = Some(fixture.interval.clone());
            if scenario.has_interval() {
                self.away.context = DecisionReadContext::for_local_user(vec![fixture.project]).ok();
                self.away.interval = Some(fixture.interval);
                self.away.items = fixture.items;
            } else if matches!(
                scenario,
                AwayCaptureScenario::None | AwayCaptureScenario::Failed
            ) {
                self.away.returned_interval = ReturnedIntervalState::Checked;
            } else {
                self.away.returned_interval = ReturnedIntervalState::Loading;
            }
            match scenario {
                AwayCaptureScenario::Failed | AwayCaptureScenario::Partial => {
                    self.away.briefing_error = Some(BRIEFING_LOAD_ERROR.to_owned());
                }
                _ => {}
            }
        }
    }

    pub(super) fn prepare_away_navigation_change(
        &mut self,
        from: AppDestination,
        to: AppDestination,
    ) {
        self.away.prepare_navigation_change(from, to);
    }

    pub(super) fn dismiss_away_briefing(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let destination = self
            .away
            .return_destination
            .take()
            .unwrap_or(AppDestination::ProjectHome);
        let focus_before_dismiss = window.focused(cx);
        let return_focus = self
            .away
            .return_focus
            .take()
            .unwrap_or_else(|| self.main_content_focus.clone());
        if destination == AppDestination::HullConversation {
            self.open_hull_conversation(window, cx);
        } else {
            self.set_destination(destination, cx);
        }
        let navigation_generation = self.away.navigation_generation;
        cx.on_next_frame(window, move |shell, window, cx| {
            let focus_unchanged = window
                .focused(cx)
                .is_none_or(|focused| Some(focused) == focus_before_dismiss);
            if shell.destination == destination
                && shell.away.navigation_generation == navigation_generation
                && focus_unchanged
            {
                return_focus.focus(window, cx);
            }
        });
    }

    pub(crate) fn away_footer_status(&self) -> AwayFooterStatus {
        self.away.footer_status()
    }

    pub(crate) fn away_footer_busy(&self) -> bool {
        self.away.presence_work != PresenceWorkState::Idle
    }

    pub(crate) fn away_briefing_available(&self) -> bool {
        self.away.interval.is_some()
            || self.away.returned_interval == ReturnedIntervalState::Checked
                && self.away.briefing_error.is_some()
    }

    pub(crate) fn away_briefing_failed(&self) -> bool {
        self.away.briefing_error.is_some()
    }

    pub(crate) fn away_footer_briefing_state(&self) -> crate::away_footer::AwayBriefingState {
        if self.away_briefing_failed() {
            crate::away_footer::AwayBriefingState::Failed
        } else if self.away_briefing_available() {
            crate::away_footer::AwayBriefingState::Available
        } else {
            crate::away_footer::AwayBriefingState::Hidden
        }
    }

    pub(crate) fn open_away_briefing(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.destination != AppDestination::AwayBriefing {
            self.away.return_focus = window.focused(cx);
        }
        self.away.focus_done_pending = true;
        self.set_destination(AppDestination::AwayBriefing, cx);
        let needs_load = self.away.returned_interval != ReturnedIntervalState::Loading
            && (self.away.briefing_error.is_some()
                || self.away.interval.is_none()
                || self.away.context.is_none());
        if needs_load {
            self.retry_away_briefing(cx);
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn briefing_project_destination_requires_a_matching_list_entry() {
        let visible_project = hull_core::ProjectId::new();
        let unrelated_project = hull_core::ProjectId::new();
        let projects = vec![hull_runtime::ProjectListItem {
            id: visible_project,
            name: "Visible project".to_owned(),
            root: None,
            created_at: None,
            order: 0,
            archived_at: None,
        }];

        assert_eq!(
            briefing_project_destination(visible_project, &projects)
                .map(|project| project.name.as_str()),
            Some("Visible project")
        );
        assert!(briefing_project_destination(unrelated_project, &projects).is_none());
    }

    #[test]
    fn incomplete_briefing_snapshot_is_not_marked_seen() {
        let project = hull_core::ProjectId::new();
        let snapshot = (AwayIntervalId::new(), EventCursor::new(42));
        let away = AwayUiState {
            context: Some(DecisionReadContext::for_local_user(vec![project]).unwrap()),
            briefing_incomplete: Some(BriefingIncomplete {
                blocked_project: project,
                blocked_cursor: EventCursor::new(43),
                payload_bytes: 2,
                payload_limit_bytes: 1,
                blocker_project_scanned_through: Some(EventCursor::new(42)),
                fully_scanned_projects: Vec::new(),
                projects_not_fully_scanned: vec![project],
                tool_activity_may_be_incomplete: true,
            }),
            snapshot_high_water: Some(snapshot),
            ..AwayUiState::default()
        };

        assert!(!should_mark_snapshot_seen(
            AppDestination::AwayBriefing,
            snapshot,
            &away
        ));
    }

    #[test]
    fn return_intent_matches_only_the_exact_returned_interval_and_cursor() {
        let id = AwayIntervalId::new();
        let other_id = AwayIntervalId::new();
        let cursor = EventCursor::new(42);
        let state = AwayUiState {
            return_snapshot: Some((id, cursor)),
            ..AwayUiState::default()
        };
        let interval = |id, end_cursor| AwayInterval {
            id,
            policy_revision: hull_core::AwayPolicyRevision::FIRST,
            started_at: hull_core::Timestamp::now(),
            start_cursor: EventCursor::new(20),
            ended: Some(hull_core::AwayIntervalEnd {
                returned_at: hull_core::Timestamp::now(),
                end_cursor,
                policy_revision: hull_core::AwayPolicyRevision::FIRST,
            }),
        };

        assert!(state.matches_return_snapshot(&interval(id, cursor)));
        assert!(!state.matches_return_snapshot(&interval(other_id, cursor)));
        assert!(!state.matches_return_snapshot(&interval(id, EventCursor::new(43))));
    }
}
