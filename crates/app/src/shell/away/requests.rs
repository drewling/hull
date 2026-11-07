use super::super::runtime_data::RuntimeHostData;
use super::*;
use hull_core::SetPresenceInput;

impl AppShell {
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
                Some("Away status is unavailable until Hull connects.".to_owned());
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
                Some("Away status is unknown. Refresh Hull before changing it.".to_owned());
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
                Some("Away status is unavailable until Hull connects.".to_owned());
            cx.notify();
            return;
        };
        let interval = match requested_mode {
            PresenceMode::Away => Some(AwayIntervalId::new()),
            PresenceMode::Present => policy.active_interval,
        };
        if requested_mode == PresenceMode::Present && interval.is_none() {
            self.away.status_error =
                Some("Hull could not record your return. Try turning Away off again.".to_owned());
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
            let succeeded = result.is_ok();
            let return_snapshot = if succeeded && requested_mode == PresenceMode::Present {
                match interval {
                    Some(interval_id) => data
                        .load_latest_returned_away_interval()
                        .await
                        .ok()
                        .flatten()
                        .filter(|returned| returned.id == interval_id)
                        .and_then(|returned| {
                            returned.ended.map(|ended| (returned.id, ended.end_cursor))
                        }),
                    None => None,
                }
            } else {
                None
            };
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
                            shell.away.snapshot_high_water = None;
                            shell.load_latest_returned_interval(data.clone(), cx);
                        } else if !is_present {
                            shell.away.clear_return_intent();
                            shell.away.interval = None;
                            shell.away.context = None;
                            shell.away.items.clear();
                        }
                    }
                    Err(error) => {
                        shell.away.clear_return_intent();
                        shell.away.policy = None;
                        tracing::warn!(%error, "could not load Away status");
                        shell.away.status_error =
                            Some("Away status could not load. Try again in a moment.".to_owned());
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
                        shell.load_away_briefing(data.clone(), interval.id, cx);
                    }
                    Ok(None) => {
                        shell.away.interval = None;
                        shell.away.context = None;
                        shell.away.items.clear();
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
                    .load_away_briefing_page(context, interval)
                    .await
                    .map(|page| (None, page)),
                None => match data.load_away_decision_context().await {
                    Ok(context) => {
                        let page_result = data
                            .load_away_briefing_page(context.clone(), interval)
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
                        let has_activity = !page.items.is_empty() || page.incomplete.is_some();
                        let incomplete = page.incomplete;
                        if let Some(context) = context {
                            shell.away.context = Some(context);
                        }
                        shell.away.items.clear();
                        shell.away.snapshot_high_water = Some(snapshot);
                        shell.away.items.extend(page.items);
                        shell.away.briefing_incomplete = incomplete;
                        shell.away.briefing_error = None;
                        if shell
                            .away
                            .finish_return_briefing_load(snapshot, has_activity)
                        {
                            shell.set_destination(AppDestination::AwayBriefing, cx);
                        }
                    }
                    Err(_error) => {
                        shell.away.clear_return_intent();
                        tracing::warn!("could not load Away briefing page");
                        shell.away.briefing_error = Some(BRIEFING_LOAD_ERROR.to_owned());
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn retry_away_briefing(&mut self, cx: &mut Context<Self>) {
        #[cfg(any(test, feature = "offscreen-capture"))]
        if self.capture_mode && self.away.capture_scenario == Some(AwayCaptureScenario::Failed) {
            self.away.focus_done_pending = true;
            self.away.capture_scenario = Some(AwayCaptureScenario::Rows);
            self.away.briefing_error = None;
            self.away.interval = self.away.capture_interval.clone();
            if let Some(project) = self.away.capture_project {
                self.away.items = away_capture::rows(project, 0..4);
            }
            self.away.context = self
                .away
                .capture_project
                .and_then(|project| DecisionReadContext::for_local_user(vec![project]).ok());
            cx.notify();
            return;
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
        self.load_away_briefing(data, interval, cx);
        cx.notify();
    }
}
