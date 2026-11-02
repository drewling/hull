use gpui::{Context, FontWeight, IntoElement, Window, div, prelude::*, px};
use gpui_component::{
    Disableable, IconName, Sizable,
    button::{Button, ButtonVariants},
};
use hull_core::{
    AwayInterval, AwayIntervalId, AwayPolicy, BriefingCursor, BriefingIncomplete, BriefingItem,
    BriefingKind, EventCursor, PresenceMode, SetPresenceInput,
};
use hull_runtime::DecisionReadContext;

use crate::{
    away_footer::AwayFooterStatus,
    components::{empty_state, error_state, loading_state},
    theme::{
        BODY_SIZE, CHAT_COLUMN_MAX_WIDTH, INBOX_DECISION_ROW_HEIGHT, META_SIZE, PAGE_TITLE_LINE,
        PAGE_TITLE_SIZE, Theme, spacing,
    },
};

#[cfg(any(test, feature = "offscreen-capture"))]
use super::away_capture::{self, AwayCaptureData, AwayCaptureScenario};
use super::{AppDestination, AppShell, runtime_data::RuntimeHostData};

#[derive(Default)]
pub(super) struct AwayUiState {
    policy: Option<AwayPolicy>,
    presence_work: PresenceWorkState,
    status_error: Option<String>,
    interval: Option<AwayInterval>,
    returned_interval: ReturnedIntervalState,
    context: Option<DecisionReadContext>,
    items: Vec<BriefingItem>,
    next: Option<BriefingCursor>,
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
        && (!away.items.is_empty() || away.next.is_some())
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
        self.next = None;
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
        append: bool,
    ) -> bool {
        if !self.open_after_return {
            return false;
        }
        let should_open = has_unseen_return_activity(snapshot, self.seen_snapshot, has_activity);
        if has_activity || !append {
            self.open_after_return = false;
        }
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
    pub(super) fn prepare_partial_away_capture_for_test(&mut self) {
        let Some(fixture) = AwayCaptureData::new(AwayCaptureScenario::Partial) else {
            return;
        };
        self.capture_mode = true;
        self.destination = AppDestination::AwayBriefing;
        self.away.return_destination = Some(AppDestination::ProjectHome);
        self.away.capture_scenario = Some(AwayCaptureScenario::Partial);
        self.away.capture_project = Some(fixture.project);
        self.away.capture_interval = Some(fixture.interval.clone());
        self.away.context = DecisionReadContext::for_local_user(vec![fixture.project]).ok();
        self.away.interval = Some(fixture.interval);
        self.away.items = fixture.items;
        self.away.next = Some(BriefingCursor::from_encoded("capture-next".to_owned()));
        self.away.briefing_error = Some(BRIEFING_LOAD_ERROR.to_owned());
        self.away.focus_done_pending = true;
    }

    #[cfg(test)]
    pub(super) fn away_capture_retry_loaded_rows_for_test(&self) -> bool {
        self.away.items.len() == 4 && self.away.briefing_error.is_none()
    }

    #[cfg(test)]
    pub(super) fn away_capture_page_loading_for_test(&self) -> bool {
        self.away.page_loading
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

    #[cfg(test)]
    pub(super) fn away_retry_has_loaded_page_for_test(&self) -> bool {
        !self.away.items.is_empty() && self.away.next.is_some()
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
                AwayCaptureScenario::Failed => {
                    self.away.briefing_error = Some(BRIEFING_LOAD_ERROR.to_owned());
                }
                AwayCaptureScenario::Partial => {
                    self.away.briefing_error = Some(BRIEFING_LOAD_ERROR.to_owned());
                    self.away.next = Some(BriefingCursor::from_encoded("capture-next".to_owned()));
                }
                AwayCaptureScenario::Paged => {
                    self.away.next = Some(BriefingCursor::from_encoded("capture-next".to_owned()));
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

    pub(crate) fn initialize_away(&mut self, cx: &mut Context<Self>) {
        let briefing_open = self.destination == AppDestination::AwayBriefing;
        self.away.reset_for_host(briefing_open);
        if self.capture_mode {
            return;
        }
        self.away.presence_work = PresenceWorkState::LoadingPolicy;
        self.away.status_error = None;
        let Some(data) = self.host_runtime_data() else {
            self.away.presence_work = PresenceWorkState::Idle;
            self.away.status_error =
                Some("Away status is unavailable until Runtime connects.".to_owned());
            cx.notify();
            return;
        };
        self.fetch_away_policy(data, true, cx);
    }

    pub(crate) fn request_away_mode(
        &mut self,
        requested: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.away.presence_work != PresenceWorkState::Idle {
            return;
        }
        let Some(policy) = self.away.policy.clone() else {
            self.away.status_error =
                Some("Away status is unknown. Refresh Runtime before changing it.".to_owned());
            cx.notify();
            return;
        };
        let requested_mode = if requested {
            PresenceMode::Away
        } else {
            PresenceMode::Present
        };
        if policy.mode == requested_mode {
            return;
        }
        let Some(data) = self.host_runtime_data() else {
            self.away.status_error =
                Some("Away status is unavailable until Runtime connects.".to_owned());
            cx.notify();
            return;
        };
        let interval = match requested_mode {
            PresenceMode::Away => Some(AwayIntervalId::new()),
            PresenceMode::Present => policy.active_interval,
        };
        if requested_mode == PresenceMode::Present && interval.is_none() {
            self.away.status_error = Some(
                "Away mode is active but its interval is unavailable. The return was not recorded."
                    .to_owned(),
            );
            cx.notify();
            return;
        }
        let input = SetPresenceInput {
            command_id: hull_core::CommandId::new(),
            actor: hull_core::Actor::User,
            expected_revision: policy.revision,
            mode: requested_mode,
            interval,
        };
        let navigation_generation = self.away.navigation_generation;
        let host_generation = self.away.host_generation;
        if requested_mode == PresenceMode::Present {
            self.away.return_focus = window.focused(cx);
        }
        self.away.presence_work = PresenceWorkState::UpdatingPresence;
        self.away.status_error = None;
        cx.notify();
        let weak = cx.entity().downgrade();
        cx.spawn(async move |_, cx| {
            let result = data.set_away_presence(input).await;
            let return_snapshot = result.as_ref().ok().and_then(|receipt| {
                interval
                    .zip(receipt.last_cursor)
                    .filter(|_| requested_mode == PresenceMode::Present)
            });
            let succeeded = result.is_ok();
            let _ = weak.update(cx, |shell, cx| {
                if shell.away.host_generation != host_generation || !data.is_accepting_reads() {
                    return;
                }
                if let Err(error) = result {
                    tracing::warn!(%error, "could not change Away mode; refreshing status");
                    shell.away.status_error = Some(
                        "Away mode could not be changed. Current status is being refreshed."
                            .to_owned(),
                    );
                }
                shell.away.record_presence_change(
                    requested_mode,
                    succeeded,
                    navigation_generation,
                    return_snapshot,
                );
                shell.away.presence_work = PresenceWorkState::LoadingPolicy;
                shell.fetch_away_policy(data.clone(), true, cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn fetch_away_policy(
        &mut self,
        data: RuntimeHostData,
        load_returned_interval: bool,
        cx: &mut Context<Self>,
    ) {
        let request_id = self.away.begin_policy_request();
        let host_generation = self.away.host_generation;
        self.away.invalidate_returned_interval_request();
        self.away.invalidate_briefing_request();
        let weak = cx.entity().downgrade();
        cx.spawn(async move |_, cx| {
            let result = data.load_away_policy().await;
            let _ = weak.update(cx, |shell, cx| {
                if shell.away.host_generation != host_generation
                    || !shell.away.is_current_policy_request(request_id)
                    || !data.is_accepting_reads()
                {
                    return;
                }
                shell.away.presence_work = PresenceWorkState::Idle;
                match result {
                    Ok(policy) => {
                        let is_present = policy.mode == PresenceMode::Present;
                        shell.away.policy = Some(policy);
                        if is_present && load_returned_interval {
                            shell.away.returned_interval = ReturnedIntervalState::Unchecked;
                            shell.away.interval = None;
                            shell.away.context = None;
                            shell.away.items.clear();
                            shell.away.next = None;
                            shell.away.snapshot_high_water = None;
                            shell.load_latest_returned_interval(data.clone(), cx);
                        } else if !is_present {
                            shell.away.clear_return_intent();
                            shell.away.interval = None;
                            shell.away.context = None;
                            shell.away.items.clear();
                            shell.away.next = None;
                        }
                    }
                    Err(error) => {
                        shell.away.clear_return_intent();
                        shell.away.policy = None;
                        tracing::warn!(%error, "could not load Away status");
                        shell.away.status_error = Some("Away status is unavailable.".to_owned());
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn load_latest_returned_interval(&mut self, data: RuntimeHostData, cx: &mut Context<Self>) {
        let request_id = self.away.begin_returned_interval_request();
        let host_generation = self.away.host_generation;
        self.away.invalidate_briefing_request();
        self.away.returned_interval = ReturnedIntervalState::Loading;
        self.away.briefing_error = None;
        let weak = cx.entity().downgrade();
        cx.spawn(async move |_, cx| {
            let result = data.load_latest_returned_away_interval().await;
            let _ = weak.update(cx, |shell, cx| {
                if shell.away.host_generation != host_generation
                    || !shell.away.is_current_returned_interval_request(request_id)
                    || !data.is_accepting_reads()
                {
                    return;
                }
                shell.away.returned_interval = ReturnedIntervalState::Checked;
                match result {
                    Ok(Some(interval)) => {
                        if !shell.away.matches_return_snapshot(&interval) {
                            shell.away.clear_return_intent();
                        }
                        shell.away.interval = Some(interval.clone());
                        shell.load_away_briefing(data.clone(), interval.id, None, false, cx);
                    }
                    Ok(None) => {
                        shell.away.interval = None;
                        shell.away.context = None;
                        shell.away.items.clear();
                        shell.away.next = None;
                        shell.away.briefing_incomplete = None;
                        shell.away.clear_return_intent();
                    }
                    Err(_error) => {
                        shell.away.interval = None;
                        shell.away.clear_return_intent();
                        tracing::warn!("could not recover latest returned Away interval");
                        shell.away.briefing_error = Some(BRIEFING_LOAD_ERROR.to_owned());
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn load_away_briefing(
        &mut self,
        data: RuntimeHostData,
        interval: AwayIntervalId,
        cursor: Option<BriefingCursor>,
        append: bool,
        cx: &mut Context<Self>,
    ) {
        let request_id = self.away.begin_briefing_request();
        let navigation_generation = self.away.navigation_generation;
        let host_generation = self.away.host_generation;
        self.away.briefing_error = None;
        let context = self.away.context.clone();
        let weak = cx.entity().downgrade();
        cx.spawn(async move |_, cx| {
            let result = match context {
                Some(context) => data
                    .load_away_briefing_page(context, interval, cursor)
                    .await
                    .map(|page| (None, page)),
                None => match data.load_away_decision_context().await {
                    Ok(context) => {
                        let page_result = data
                            .load_away_briefing_page(context.clone(), interval, cursor)
                            .await;
                        page_result.map(|page| (Some(context), page))
                    }
                    Err(error) => Err(error),
                },
            };
            let _ = weak.update(cx, |shell, cx| {
                if shell.away.host_generation != host_generation
                    || !shell.away.is_current_briefing_request(request_id)
                    || shell.away.navigation_generation != navigation_generation
                    || !data.is_accepting_reads()
                    || shell
                        .away
                        .interval
                        .as_ref()
                        .is_none_or(|current| current.id != interval)
                {
                    return;
                }
                shell.away.page_loading = false;
                match result {
                    Ok((context, page)) => {
                        let snapshot = (page.interval, page.high_water);
                        let has_activity = !page.items.is_empty()
                            || page.next.is_some()
                            || page.incomplete.is_some();
                        let incomplete = page.incomplete;
                        if let Some(context) = context {
                            shell.away.context = Some(context);
                        }
                        if !append {
                            shell.away.items.clear();
                            shell.away.snapshot_high_water = Some(snapshot);
                        }
                        shell.away.items.extend(page.items);
                        shell.away.next = if incomplete.is_some() {
                            None
                        } else {
                            page.next
                        };
                        shell.away.briefing_incomplete = incomplete;
                        shell.away.briefing_error = None;
                        if shell
                            .away
                            .finish_return_briefing_load(snapshot, has_activity, append)
                        {
                            shell.set_destination(AppDestination::AwayBriefing, cx);
                        }
                    }
                    Err(_error) => {
                        if !append {
                            shell.away.clear_return_intent();
                        }
                        tracing::warn!("could not load Away briefing page");
                        shell.away.briefing_error = Some(BRIEFING_LOAD_ERROR.to_owned());
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn request_more_away_briefing(&mut self, cx: &mut Context<Self>) {
        #[cfg(any(test, feature = "offscreen-capture"))]
        if self.capture_mode
            && matches!(
                self.away.capture_scenario,
                Some(AwayCaptureScenario::Paged | AwayCaptureScenario::Partial)
            )
        {
            self.request_more_away_capture(cx);
            return;
        }
        let (Some(data), Some(interval), Some(cursor)) = (
            self.host_runtime_data(),
            self.away.interval.as_ref().map(|interval| interval.id),
            self.away.next.clone(),
        ) else {
            return;
        };
        self.load_away_briefing(data, interval, Some(cursor), true, cx);
    }

    pub(super) fn retry_away_briefing(&mut self, cx: &mut Context<Self>) {
        #[cfg(any(test, feature = "offscreen-capture"))]
        if self.capture_mode {
            match self.away.capture_scenario {
                Some(AwayCaptureScenario::Failed) => {
                    self.away.focus_done_pending = true;
                    self.away.capture_scenario = Some(AwayCaptureScenario::Rows);
                    self.away.briefing_error = None;
                    self.away.interval = self.away.capture_interval.clone();
                    if let Some(project) = self.away.capture_project {
                        self.away.items = away_capture::rows(project, 0..4);
                    }
                    self.away.context = self.away.capture_project.and_then(|project| {
                        DecisionReadContext::for_local_user(vec![project]).ok()
                    });
                    cx.notify();
                    return;
                }
                Some(AwayCaptureScenario::Partial) => {
                    self.away.focus_done_pending = true;
                    self.request_more_away_capture(cx);
                    cx.notify();
                    return;
                }
                _ => {}
            }
        }
        let Some(data) = self.host_runtime_data() else {
            self.away.briefing_error = Some(BRIEFING_LOAD_ERROR.to_owned());
            cx.notify();
            return;
        };
        self.away.focus_done_pending = true;
        let Some(interval) = self.away.interval.as_ref().map(|interval| interval.id) else {
            self.away.returned_interval = ReturnedIntervalState::Unchecked;
            self.away.briefing_error = None;
            self.load_latest_returned_interval(data, cx);
            cx.notify();
            return;
        };
        if self.away.context.is_none() {
            self.away.items.clear();
            self.away.next = None;
        }
        let cursor = self.away.next.clone();
        let append = cursor.is_some();
        self.load_away_briefing(data, interval, cursor, append, cx);
        cx.notify();
    }

    #[cfg(any(test, feature = "offscreen-capture"))]
    fn request_more_away_capture(&mut self, cx: &mut Context<Self>) {
        let (Some(interval), Some(project)) = (
            self.away.interval.as_ref().map(|interval| interval.id),
            self.away.capture_project,
        ) else {
            return;
        };
        let request_id = self.away.begin_briefing_request();
        let navigation_generation = self.away.navigation_generation;
        let host_generation = self.away.host_generation;
        let weak = cx.entity().downgrade();
        cx.spawn(async move |_, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_secs(2))
                .await;
            let _ = weak.update(cx, |shell, cx| {
                if shell.away.host_generation != host_generation
                    || !shell.away.is_current_briefing_request(request_id)
                    || shell.away.navigation_generation != navigation_generation
                    || shell
                        .away
                        .interval
                        .as_ref()
                        .is_none_or(|current| current.id != interval)
                {
                    return;
                }
                shell.away.items.extend(away_capture::rows(project, 4..8));
                shell.away.next = None;
                shell.away.briefing_error = None;
                shell.away.capture_scenario = Some(AwayCaptureScenario::Rows);
                shell.away.page_loading = false;
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn render_away_content(
        &mut self,
        theme: &Theme,
        window: &mut Window,
        shell: &gpui::WeakEntity<AppShell>,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        self.focus_away_done_when_pending(window, cx);
        self.mark_visible_away_snapshot(cx);
        let content = self.render_away_header(theme, shell);
        let content = if self.away.interval.is_some() {
            self.render_loaded_away_content(content, theme, shell, cx)
        } else {
            self.render_unloaded_away_content(content, theme, cx)
        };
        div()
            .id("away-briefing-scroll")
            .flex_1()
            .h_full()
            .overflow_y_scroll()
            .bg(theme.bg)
            .child(
                div().w_full().flex().justify_center().child(
                    div()
                        .w_full()
                        .max_w(px(CHAT_COLUMN_MAX_WIDTH))
                        .px(px(spacing::LG))
                        .py(px(spacing::XL))
                        .child(content),
                ),
            )
            .into_any_element()
    }

    fn focus_away_done_when_pending(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.away.focus_done_pending {
            self.away.focus_done_pending = false;
            let done_focus = window
                .with_id("away-briefing-scroll", |window| {
                    window.with_id(std::any::type_name::<Button>(), |window| {
                        window
                            .use_keyed_state("away-briefing-dismiss", cx, |_, cx| cx.focus_handle())
                    })
                })
                .read(cx)
                .clone();
            #[cfg(test)]
            let _ = self.away.done_focus.replace(done_focus.clone());
            cx.on_next_frame(window, move |shell, window, cx| {
                if shell.destination == AppDestination::AwayBriefing {
                    done_focus.focus(window, cx);
                }
            });
        }
    }

    fn mark_visible_away_snapshot(&self, cx: &mut Context<Self>) {
        if let Some(snapshot) = self.away.snapshot_high_water
            && should_mark_snapshot_seen(self.destination, snapshot, &self.away)
        {
            let weak = cx.entity().downgrade();
            cx.defer(move |cx| {
                let _ = weak.update(cx, |shell, _cx| {
                    if should_mark_snapshot_seen(shell.destination, snapshot, &shell.away) {
                        shell.away.seen_snapshot = Some(snapshot);
                    }
                });
            });
        }
    }

    fn render_away_header(&self, theme: &Theme, shell: &gpui::WeakEntity<AppShell>) -> gpui::Div {
        let mut content = div().flex().flex_col().w_full().gap(px(spacing::MD)).child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_size(px(PAGE_TITLE_SIZE))
                        .line_height(px(PAGE_TITLE_LINE))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child("While you were away"),
                )
                .child(
                    Button::new("away-briefing-dismiss")
                        .label("Done")
                        .small()
                        .ghost()
                        .on_click({
                            let weak = shell.clone();
                            move |_, window, cx| {
                                let _ = weak.update(cx, |shell, cx| {
                                    shell.dismiss_away_briefing(window, cx);
                                });
                            }
                        }),
                ),
        );
        if let Some(interval) = &self.away.interval {
            let away_since = crate::format::local_month_day_time(interval.started_at);
            let label = match interval.ended {
                Some(end) => format!(
                    "Away since {away_since} · Returned {}",
                    crate::format::local_month_day_time(end.returned_at)
                ),
                None => format!("Away since {away_since}"),
            };
            content = content.child(
                div()
                    .text_size(px(META_SIZE))
                    .text_color(theme.text_muted)
                    .child(label),
            );
        }
        if let Some(error) = &self.away.status_error {
            content = content.child(div().text_color(theme.status_waiting).child(error.clone()));
        }
        content = content.child(
            div()
                .text_size(px(META_SIZE))
                .text_color(theme.text_muted)
                .child("Only recorded activity is shown."),
        );
        content
    }

    fn render_loaded_away_content(
        &mut self,
        mut content: gpui::Div,
        theme: &Theme,
        shell: &gpui::WeakEntity<AppShell>,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        #[cfg(any(test, feature = "offscreen-capture"))]
        let long_reference = self
            .away
            .capture_scenario
            .is_some_and(AwayCaptureScenario::has_long_reference);
        #[cfg(not(any(test, feature = "offscreen-capture")))]
        let long_reference = false;
        for item in &self.away.items {
            let project = briefing_project_destination(item.project, &self.project_items);
            content = content.child(briefing_item(item, theme, shell, long_reference, project));
        }
        if let Some(notice) = self.render_away_incomplete_notice(theme, cx) {
            content = content.child(notice);
        }
        if self.away.briefing_error.is_some() {
            let message = if self.away.items.is_empty() {
                BRIEFING_LOAD_ERROR
            } else {
                "Some items could not be loaded."
            };
            content = content.child(self.render_away_retry(message, theme, cx));
        } else if self.away.page_loading {
            content = content.child(loading_state(
                "Loading what happened while you were away…",
                theme,
            ));
        } else if self.away.items.is_empty()
            && self.away.context.is_some()
            && self.away.next.is_none()
        {
            content = content.child(empty_state(
                IconName::Inbox,
                "Nothing to show from your time away.",
                "",
                theme,
            ));
        }
        if self.away.next.is_some() {
            content = content.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(spacing::SM))
                    .text_size(px(META_SIZE))
                    .text_color(theme.text_muted)
                    .child(format!("{} shown", self.away.items.len()))
                    .child(
                        Button::new("away-briefing-more")
                            .label(if self.away.page_loading {
                                "Loading…"
                            } else {
                                "Load more"
                            })
                            .small()
                            .ghost()
                            .disabled(self.away.page_loading)
                            .on_click(cx.listener(|shell, _, _, cx| {
                                shell.request_more_away_briefing(cx);
                            })),
                    ),
            );
        }
        content
    }

    fn render_away_incomplete_notice(
        &mut self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<gpui::Div> {
        let incomplete = self.away.briefing_incomplete.as_ref()?;
        let mut message = format!(
            "An event payload of {} bytes exceeds the {}-byte limit in project {} at cursor {}. Readable results from the scanned scope are shown. {} projects were fully scanned and {} were not fully scanned. No safe continuation is available.",
            incomplete.payload_bytes,
            incomplete.payload_limit_bytes,
            incomplete.blocked_project,
            incomplete.blocked_cursor.get(),
            incomplete.fully_scanned_projects.len(),
            incomplete.projects_not_fully_scanned.len(),
        );
        let unscanned_projects = incomplete
            .projects_not_fully_scanned
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join(", ");
        message.push_str(" Not fully scanned project IDs: ");
        message.push_str(&unscanned_projects);
        message.push('.');
        if incomplete.additional_items_omitted {
            message
                .push_str(" The page limit also hides additional results from the readable scope.");
        }
        if incomplete.tool_activity_may_be_incomplete {
            message.push_str(" Tool activity summaries may also be incomplete.");
        }
        let mut notice = div()
            .flex()
            .flex_col()
            .gap(px(spacing::XS))
            .pt(px(spacing::MD))
            .text_size(px(META_SIZE))
            .text_color(theme.status_waiting)
            .child("Briefing is incomplete.")
            .child(message);
        if self.away.briefing_error.is_none() {
            notice = notice.child(
                Button::new("away-briefing-retry-incomplete")
                    .label(if self.away.page_loading {
                        "Retrying…"
                    } else {
                        "Retry from beginning"
                    })
                    .small()
                    .ghost()
                    .disabled(self.away.page_loading)
                    .on_click(cx.listener(|shell, _, _, cx| {
                        shell.retry_away_briefing(cx);
                    })),
            );
        }
        Some(notice)
    }

    fn render_unloaded_away_content(
        &mut self,
        content: gpui::Div,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        if self.away.briefing_error.is_some() {
            return content.child(self.render_away_retry(BRIEFING_LOAD_ERROR, theme, cx));
        }
        if self.away.returned_interval == ReturnedIntervalState::Checked {
            return content.child(empty_state(
                IconName::Calendar,
                "No time away recorded yet.",
                "",
                theme,
            ));
        }
        if self.away.returned_interval == ReturnedIntervalState::Loading {
            return content.child(loading_state(
                "Loading what happened while you were away…",
                theme,
            ));
        }
        content
    }

    fn render_away_retry(
        &mut self,
        message: &'static str,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let can_retry = self.host_runtime_data().is_some()
            || cfg!(any(test, feature = "offscreen-capture")) && self.capture_mode;
        if can_retry {
            error_state(
                "away-briefing-retry",
                message,
                self.away.page_loading,
                cx.listener(|shell, _, _, cx| shell.retry_away_briefing(cx)),
                theme,
            )
            .into_any_element()
        } else {
            div()
                .text_color(theme.status_error)
                .child(message)
                .into_any_element()
        }
    }
}

fn briefing_item(
    item: &BriefingItem,
    theme: &Theme,
    shell: &gpui::WeakEntity<AppShell>,
    long_reference: bool,
    project: Option<&hull_runtime::ProjectListItem>,
) -> impl IntoElement {
    let kind = match item.kind {
        BriefingKind::WorkCompleted => "Work completed",
        BriefingKind::DecisionAnswered => "Decision answered",
        BriefingKind::Failure => "A failure was recorded",
        BriefingKind::Blocked => "Work is blocked",
        BriefingKind::Waiting => "Waiting for a response",
        BriefingKind::Uncertain => "Outcome uncertain",
    };
    let project_reference = project.map_or_else(
        || "Project activity".to_owned(),
        |project| format!("Project: {}", project.name),
    );
    let marker_color = match item.kind {
        BriefingKind::Failure => theme.status_error,
        BriefingKind::Blocked | BriefingKind::Uncertain => theme.status_waiting,
        BriefingKind::WorkCompleted | BriefingKind::DecisionAnswered | BriefingKind::Waiting => {
            theme.text_faint
        }
    };
    let mut reference_labels = vec![project_reference];
    if item.task.is_some() {
        reference_labels.push("Task activity".to_owned());
    }
    if item.decision.is_some() {
        reference_labels.push("Decision activity".to_owned());
    }
    if item.run.is_some() {
        reference_labels.push("Run activity".to_owned());
    }
    let references = if long_reference {
        "A very long recorded reference path showing how lengthy activity details wrap and truncate in the Away briefing at a compact window width".to_owned()
    } else {
        reference_labels.join(" · ")
    };
    let evidence_count = (!item.evidence.is_empty()).then(|| {
        let count = item.evidence.len();
        let label = if count == 1 { "item" } else { "items" };
        format!("{count} evidence {label}")
    });
    let mut heading = div()
        .w_full()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(spacing::SM))
        .child(
            div()
                .min_w_0()
                .flex_1()
                .flex()
                .items_center()
                .gap(px(spacing::XS))
                .text_size(px(BODY_SIZE))
                .font_weight(FontWeight::MEDIUM)
                .child(
                    div()
                        .size(px(spacing::SM))
                        .rounded_full()
                        .bg(marker_color)
                        .flex_shrink_0(),
                )
                .child(div().min_w_0().flex_1().truncate().child(kind)),
        );
    if let Some(actions) = briefing_item_actions(item, shell, project) {
        heading = heading.child(actions);
    }
    div()
        .flex()
        .flex_col()
        .gap(px(spacing::XS))
        .w_full()
        .min_h(px(INBOX_DECISION_ROW_HEIGHT))
        .border_b_1()
        .border_color(theme.border)
        .py(px(spacing::MD))
        .child(heading)
        .child(briefing_facts(item, theme))
        .child(
            div()
                .min_w_0()
                .flex()
                .items_center()
                .gap(px(spacing::XS))
                .text_size(px(META_SIZE))
                .text_color(theme.text_muted)
                .child(div().min_w_0().flex_1().truncate().child(references))
                .when_some(evidence_count, |line, count| {
                    line.child(
                        div()
                            .flex_shrink_0()
                            .text_color(theme.text_faint)
                            .child(count),
                    )
                }),
        )
}

fn briefing_item_actions(
    item: &BriefingItem,
    shell: &gpui::WeakEntity<AppShell>,
    project: Option<&hull_runtime::ProjectListItem>,
) -> Option<gpui::AnyElement> {
    let mut actions = div()
        .flex()
        .items_center()
        .gap(px(spacing::XS))
        .flex_shrink_0();
    let mut has_action = false;
    if let Some(decision) = item.decision {
        let weak = shell.clone();
        let project = item.project;
        let cursor = item.cursor.get();
        actions = actions.child(
            Button::new(format!("away-open-decision-{cursor}"))
                .label("Open decision")
                .small()
                .secondary()
                .on_click(move |_, window, cx| {
                    let _ = weak.update(cx, |shell, cx| {
                        shell.open_inbox_decision(project, decision, window, cx);
                    });
                }),
        );
        has_action = true;
    }
    if let Some(project) = project {
        let weak = shell.clone();
        let project_id = project.id;
        let project_name = project.name.clone();
        let project_context = format!("Open project {project_name}");
        let cursor = item.cursor.get();
        actions = actions.child(
            Button::new(format!("away-open-project-{cursor}"))
                .label("Open project")
                .small()
                .ghost()
                .accessibility_label(project_context.clone())
                .tooltip(project_context)
                .on_click(move |_, _, cx| {
                    let _ = weak.update(cx, |shell, cx| {
                        shell.switch_project(project_id, project_name.clone(), cx);
                    });
                }),
        );
        has_action = true;
    }
    has_action.then(|| actions.into_any_element())
}

fn briefing_project_destination(
    project: hull_core::ProjectId,
    projects: &[hull_runtime::ProjectListItem],
) -> Option<&hull_runtime::ProjectListItem> {
    projects.iter().find(|candidate| candidate.id == project)
}

fn briefing_facts(item: &BriefingItem, theme: &Theme) -> impl IntoElement {
    let mut facts = div().w_full().flex().flex_col().gap(px(spacing::XXXS));
    if let Some(summary) = &item.summary {
        facts = facts.child(
            div()
                .w_full()
                .min_w_0()
                .text_size(px(BODY_SIZE))
                .child(summary.clone()),
        );
    }
    if let Some(detail) = &item.detail {
        facts = facts.child(
            div()
                .w_full()
                .min_w_0()
                .text_size(px(META_SIZE))
                .text_color(theme.text_muted)
                .child(detail.clone()),
        );
    }
    if item.summary.is_none() && item.detail.is_none() {
        facts = facts.child(
            div()
                .w_full()
                .min_w_0()
                .text_size(px(META_SIZE))
                .text_color(theme.text_muted)
                .child("No details recorded."),
        );
    }
    facts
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
            next: Some(BriefingCursor::from_encoded(
                "unsafe-continuation".to_owned(),
            )),
            briefing_incomplete: Some(BriefingIncomplete {
                blocked_project: project,
                blocked_cursor: EventCursor::new(43),
                payload_bytes: 2,
                payload_limit_bytes: 1,
                blocker_project_scanned_through: Some(EventCursor::new(42)),
                fully_scanned_projects: Vec::new(),
                projects_not_fully_scanned: vec![project],
                tool_activity_may_be_incomplete: true,
                additional_items_omitted: false,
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
