use gpui::{Context, FontWeight, IntoElement, Window, div, prelude::*, px};
use gpui_component::{
    Disableable, IconName, Sizable,
    button::{Button, ButtonVariants},
};
use hull_core::{
    AwayInterval, AwayIntervalId, AwayPolicy, BriefingCursor, BriefingItem, BriefingKind,
    EventCursor, PresenceMode, SetPresenceInput,
};
use hull_runtime::DecisionReadContext;

use crate::{
    away_footer::AwayFooterStatus,
    components::{empty_state_title_only, error_state, loading_state},
    theme::{
        BODY_SIZE, CHAT_COLUMN_MAX_WIDTH, INBOX_DECISION_ROW_HEIGHT, META_SIZE, PAGE_TITLE_LINE,
        PAGE_TITLE_SIZE, Theme, spacing,
    },
};

use super::{
    AppDestination, AppShell,
    away_capture::{self, AwayCaptureData, AwayCaptureScenario},
    runtime_data::RuntimeProjectData,
};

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
    page_loading: bool,
    briefing_error: Option<String>,
    open_after_return: bool,
    return_destination: Option<AppDestination>,
    return_focus: Option<gpui::FocusHandle>,
    focus_done_pending: bool,
    snapshot_high_water: Option<(AwayIntervalId, EventCursor)>,
    seen_snapshot: Option<(AwayIntervalId, EventCursor)>,
    navigation_generation: u64,
    policy_request_id: u64,
    returned_interval_request_id: u64,
    briefing_request_id: u64,
    capture_scenario: Option<AwayCaptureScenario>,
    capture_project: Option<hull_core::ProjectId>,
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
    current_snapshot: Option<(AwayIntervalId, EventCursor)>,
    context_loaded: bool,
    page_loading: bool,
    has_error: bool,
    has_activity: bool,
) -> bool {
    destination == AppDestination::AwayBriefing
        && current_snapshot == Some(snapshot)
        && context_loaded
        && !page_loading
        && !has_error
        && has_activity
}

impl AwayUiState {
    pub(super) fn set_focus_done_pending(&mut self, pending: bool) {
        self.focus_done_pending = pending;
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
    ) {
        self.open_after_return = requested_mode == PresenceMode::Present
            && succeeded
            && self.navigation_generation == request_navigation_generation;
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
                self.away.context =
                    hull_runtime::DecisionReadContext::for_local_user(vec![fixture.project]).ok();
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

    pub(crate) fn open_away_briefing(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.destination != AppDestination::AwayBriefing {
            self.away.return_focus = window.focused(cx);
        }
        self.set_destination(AppDestination::AwayBriefing, cx);
        let needs_load = self.away.returned_interval != ReturnedIntervalState::Loading
            && (self.away.interval.is_none() || self.away.context.is_none());
        if needs_load {
            self.retry_away_briefing(cx);
        }
    }

    pub(crate) fn initialize_away(&mut self, cx: &mut Context<Self>) {
        if self.capture_mode
            || self.away.presence_work != PresenceWorkState::Idle
            || self.away.policy.is_some()
        {
            return;
        }
        self.away.presence_work = PresenceWorkState::LoadingPolicy;
        self.away.status_error = None;
        let Some(data) = self.runtime_data.clone() else {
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
        let Some(data) = self.runtime_data.clone() else {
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
        if requested_mode == PresenceMode::Present {
            self.away.return_focus = window.focused(cx);
        }
        self.away.presence_work = PresenceWorkState::UpdatingPresence;
        self.away.status_error = None;
        cx.notify();
        let weak = cx.entity().downgrade();
        cx.spawn(async move |_, cx| {
            let result = data.set_away_presence(input).await;
            let succeeded = result.is_ok();
            let _ = weak.update(cx, |shell, cx| {
                if let Err(error) = result {
                    tracing::warn!(%error, "could not change Away mode; refreshing status");
                    shell.away.status_error = Some(
                        "Away mode could not be changed. Current status is being refreshed."
                            .to_owned(),
                    );
                }
                shell
                    .away
                    .record_presence_change(requested_mode, succeeded, navigation_generation);
                shell.away.presence_work = PresenceWorkState::LoadingPolicy;
                shell.fetch_away_policy(data.clone(), true, cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn fetch_away_policy(
        &mut self,
        data: RuntimeProjectData,
        load_returned_interval: bool,
        cx: &mut Context<Self>,
    ) {
        let request_id = self.away.begin_policy_request();
        self.away.invalidate_returned_interval_request();
        self.away.invalidate_briefing_request();
        let weak = cx.entity().downgrade();
        cx.spawn(async move |_, cx| {
            let result = data.load_away_policy().await;
            let _ = weak.update(cx, |shell, cx| {
                if !shell.away.is_current_policy_request(request_id) {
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

    fn load_latest_returned_interval(&mut self, data: RuntimeProjectData, cx: &mut Context<Self>) {
        let request_id = self.away.begin_returned_interval_request();
        self.away.invalidate_briefing_request();
        self.away.returned_interval = ReturnedIntervalState::Loading;
        self.away.briefing_error = None;
        let weak = cx.entity().downgrade();
        cx.spawn(async move |_, cx| {
            let result = data.load_latest_returned_away_interval().await;
            let _ = weak.update(cx, |shell, cx| {
                if !shell.away.is_current_returned_interval_request(request_id) {
                    return;
                }
                shell.away.returned_interval = ReturnedIntervalState::Checked;
                match result {
                    Ok(Some(interval)) => {
                        // The Present transition is committed before this read, so its latest
                        // returned interval is the one created by that transition.
                        shell.away.interval = Some(interval.clone());
                        shell.load_away_briefing(data.clone(), interval.id, None, false, cx);
                    }
                    Ok(None) => {
                        shell.away.interval = None;
                        shell.away.context = None;
                        shell.away.items.clear();
                        shell.away.next = None;
                        shell.away.open_after_return = false;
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
        data: RuntimeProjectData,
        interval: AwayIntervalId,
        cursor: Option<BriefingCursor>,
        append: bool,
        cx: &mut Context<Self>,
    ) {
        let request_id = self.away.begin_briefing_request();
        let navigation_generation = self.away.navigation_generation;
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
                if !shell.away.is_current_briefing_request(request_id)
                    || shell.away.navigation_generation != navigation_generation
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
                        let has_activity = !page.items.is_empty() || page.next.is_some();
                        if let Some(context) = context {
                            shell.away.context = Some(context);
                        }
                        if !append {
                            shell.away.items.clear();
                            shell.away.snapshot_high_water = Some(snapshot);
                        }
                        shell.away.items.extend(page.items);
                        shell.away.next = page.next;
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
            self.runtime_data.clone(),
            self.away.interval.as_ref().map(|interval| interval.id),
            self.away.next.clone(),
        ) else {
            return;
        };
        self.load_away_briefing(data, interval, Some(cursor), true, cx);
    }

    fn retry_away_briefing(&mut self, cx: &mut Context<Self>) {
        if self.capture_mode {
            match self.away.capture_scenario {
                Some(AwayCaptureScenario::Failed) => {
                    self.away.capture_scenario = Some(AwayCaptureScenario::Rows);
                    self.away.briefing_error = None;
                    self.away.interval = self.away.capture_interval.clone();
                    if let Some(project) = self.away.capture_project {
                        self.away.items = away_capture::rows(project, 0..4);
                    }
                    self.away.context = self.away.capture_project.and_then(|project| {
                        hull_runtime::DecisionReadContext::for_local_user(vec![project]).ok()
                    });
                    cx.notify();
                    return;
                }
                Some(AwayCaptureScenario::Partial) => {
                    self.request_more_away_capture(cx);
                    return;
                }
                _ => {}
            }
        }
        let Some(data) = self.runtime_data.clone() else {
            self.away.briefing_error = Some(BRIEFING_LOAD_ERROR.to_owned());
            cx.notify();
            return;
        };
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
        self.load_away_briefing(
            data,
            interval,
            self.away.next.clone(),
            !self.away.items.is_empty(),
            cx,
        );
    }

    fn request_more_away_capture(&mut self, cx: &mut Context<Self>) {
        let (Some(interval), Some(project)) = (
            self.away.interval.as_ref().map(|interval| interval.id),
            self.away.capture_project,
        ) else {
            return;
        };
        let request_id = self.away.begin_briefing_request();
        let navigation_generation = self.away.navigation_generation;
        let weak = cx.entity().downgrade();
        cx.spawn(async move |_, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_secs(2))
                .await;
            let _ = weak.update(cx, |shell, cx| {
                if !shell.away.is_current_briefing_request(request_id)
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
        if self.away.focus_done_pending {
            self.away.focus_done_pending = false;
            // The mounted test tracks this Button-owned key; if it changes, give Away an owned handle.
            let done_focus = window
                .with_id("away-briefing-scroll", |window| {
                    window.with_id(std::any::type_name::<Button>(), |window| {
                        window
                            .use_keyed_state("away-briefing-dismiss", cx, |_, cx| cx.focus_handle())
                    })
                })
                .read(cx)
                .clone();
            cx.on_next_frame(window, move |shell, window, cx| {
                if shell.destination == AppDestination::AwayBriefing {
                    done_focus.focus(window, cx);
                }
            });
        }
        if let Some(snapshot) = self.away.snapshot_high_water
            && should_mark_snapshot_seen(
                self.destination,
                snapshot,
                self.away.snapshot_high_water,
                self.away.context.is_some(),
                self.away.page_loading,
                self.away.briefing_error.is_some(),
                !self.away.items.is_empty() || self.away.next.is_some(),
            )
        {
            let weak = cx.entity().downgrade();
            cx.defer(move |cx| {
                let _ = weak.update(cx, |shell, _cx| {
                    if should_mark_snapshot_seen(
                        shell.destination,
                        snapshot,
                        shell.away.snapshot_high_water,
                        shell.away.context.is_some(),
                        shell.away.page_loading,
                        shell.away.briefing_error.is_some(),
                        !shell.away.items.is_empty() || shell.away.next.is_some(),
                    ) {
                        shell.away.seen_snapshot = Some(snapshot);
                    }
                });
            });
        }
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
            let returned = interval.ended.map(|end| {
                format!(
                    "Returned {}",
                    crate::format::local_month_day_time(end.returned_at)
                )
            });
            content = content.child(
                div()
                    .text_size(px(META_SIZE))
                    .text_color(theme.text_muted)
                    .child(format!(
                        "Away since {}",
                        crate::format::local_month_day_time(interval.started_at)
                    ))
                    .when_some(returned, |row, returned| row.child(" · ").child(returned)),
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
        if self.away.interval.is_some() {
            for item in &self.away.items {
                content = content.child(briefing_item(
                    item,
                    theme,
                    shell,
                    self.away
                        .capture_scenario
                        .is_some_and(AwayCaptureScenario::has_long_reference),
                ));
            }
            if self.away.briefing_error.is_some() {
                let message = if self.away.items.is_empty() {
                    BRIEFING_LOAD_ERROR
                } else {
                    "Some items could not be loaded."
                };
                if self.runtime_data.is_some()
                    || self.capture_mode && self.away.capture_scenario.is_some()
                {
                    content = content.child(error_state(
                        "away-briefing-retry",
                        message,
                        self.away.page_loading,
                        cx.listener(|shell, _, _, cx| shell.retry_away_briefing(cx)),
                        theme,
                    ));
                } else {
                    content = content.child(div().text_color(theme.status_error).child(message));
                }
            } else if self.away.page_loading {
                content = content.child(loading_state(
                    "Loading what happened while you were away…",
                    theme,
                ));
            } else if self.away.items.is_empty()
                && self.away.context.is_some()
                && self.away.next.is_none()
            {
                content = content.child(empty_state_title_only(
                    IconName::Inbox,
                    "Nothing to show from your time away.",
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
        } else if self.away.briefing_error.is_some() {
            if self.runtime_data.is_some()
                || self.capture_mode && self.away.capture_scenario.is_some()
            {
                content = content.child(error_state(
                    "away-briefing-retry",
                    BRIEFING_LOAD_ERROR,
                    self.away.page_loading,
                    cx.listener(|shell, _, _, cx| shell.retry_away_briefing(cx)),
                    theme,
                ));
            } else {
                content = content.child(
                    div()
                        .text_color(theme.status_error)
                        .child(BRIEFING_LOAD_ERROR),
                );
            }
        } else if self.away.returned_interval == ReturnedIntervalState::Checked {
            content = content.child(empty_state_title_only(
                IconName::Calendar,
                "No time away recorded yet.",
                theme,
            ));
        } else if self.away.returned_interval == ReturnedIntervalState::Loading {
            content = content.child(loading_state(
                "Loading what happened while you were away…",
                theme,
            ));
        }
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
}

#[cfg(test)]
mod tests {
    use super::{AwayUiState, has_unseen_return_activity};
    use hull_core::{AwayIntervalId, EventCursor, PresenceMode};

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
        let mut state = AwayUiState::default();
        state.navigation_generation = 1;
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
        assert!(state.returned_interval == super::ReturnedIntervalState::Loading);
    }

    #[test]
    fn cached_briefing_is_seen_only_after_its_visible_snapshot_renders() {
        let snapshot = (AwayIntervalId::new(), EventCursor::new(7));

        assert!(!super::should_mark_snapshot_seen(
            super::AppDestination::ProjectHome,
            snapshot,
            Some(snapshot),
            true,
            false,
            false,
            true,
        ));
        assert!(super::should_mark_snapshot_seen(
            super::AppDestination::AwayBriefing,
            snapshot,
            Some(snapshot),
            true,
            false,
            false,
            true,
        ));
        assert!(!super::should_mark_snapshot_seen(
            super::AppDestination::AwayBriefing,
            snapshot,
            Some(snapshot),
            true,
            false,
            true,
            true,
        ));
    }

    #[test]
    fn dismissing_briefing_restores_the_previous_destination() {
        let mut state = AwayUiState::default();
        state.prepare_navigation_change(
            super::AppDestination::ProjectHome,
            super::AppDestination::AwayBriefing,
        );
        assert!(state.return_destination == Some(super::AppDestination::ProjectHome));

        state.prepare_navigation_change(
            super::AppDestination::AwayBriefing,
            super::AppDestination::ProjectHome,
        );
        assert!(state.return_destination.is_none());
    }
}

fn briefing_item(
    item: &BriefingItem,
    theme: &Theme,
    shell: &gpui::WeakEntity<AppShell>,
    long_reference: bool,
) -> impl IntoElement {
    let kind = match item.kind {
        BriefingKind::WorkCompleted => "Work completed",
        BriefingKind::DecisionAnswered => "Decision answered",
        BriefingKind::Failure => "A failure was recorded",
        BriefingKind::Waiting => "Waiting for a response",
        BriefingKind::Uncertain => "Outcome uncertain",
    };
    let mut reference_labels = vec!["Project activity"];
    if item.task.is_some() {
        reference_labels.push("Task activity");
    }
    if item.decision.is_some() {
        reference_labels.push("Decision activity");
    }
    if item.run.is_some() {
        reference_labels.push("Run activity");
    }
    let references = if long_reference {
        "A very long recorded reference path showing how lengthy activity details wrap and truncate in the Away briefing at a compact window width".to_owned()
    } else {
        reference_labels.join(" · ")
    };
    let evidence_count = (!item.evidence.is_empty()).then(|| {
        let count = item.evidence.len();
        let label = if count == 1 { "item" } else { "items" };
        format!(" · {count} evidence {label}")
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
                .flex()
                .items_center()
                .gap(px(spacing::XS))
                .text_size(px(BODY_SIZE))
                .font_weight(FontWeight::MEDIUM)
                .when(item.kind == BriefingKind::Failure, |line| {
                    line.child(div().size(px(6.)).rounded_full().bg(theme.status_error))
                })
                .when(item.kind == BriefingKind::Uncertain, |line| {
                    line.child(div().size(px(6.)).rounded_full().bg(theme.status_waiting))
                })
                .child(div().min_w_0().truncate().child(kind)),
        );
    if let Some(decision) = item.decision {
        let weak = shell.clone();
        heading = heading.child(
            Button::new(format!("away-open-decision-{}", item.cursor.get()))
                .label("Open decision")
                .small()
                .ghost()
                .on_click(move |_, window, cx| {
                    let _ = weak.update(cx, |shell, cx| {
                        shell.open_inbox_decision(decision, window, cx);
                    });
                }),
        );
    }
    let card = div()
        .flex()
        .flex_col()
        .gap(px(spacing::XS))
        .w_full()
        .min_h(px(INBOX_DECISION_ROW_HEIGHT))
        .border_b_1()
        .border_color(theme.border)
        .py(px(spacing::MD))
        .child(heading)
        .child(
            div()
                .min_w_0()
                .flex()
                .items_center()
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
        );
    card
}
