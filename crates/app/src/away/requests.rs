use super::*;
#[cfg(feature = "offscreen-capture")]
use gpui::BorrowAppContext as _;
use gpui::{AsyncApp, WeakEntity};
use hull_core::{Actor, AwayBriefingPage, CommandId, SetPresenceInput};

/// Where a read chain starts; each stage hands the next one its input.
pub(super) enum Stage {
    Policy,
    Interval,
    Briefing(AwayIntervalId),
}

type BriefingRead = Option<(DecisionReadContext, AwayBriefingPage)>;

type ContinuationRead = Result<(DecisionReadContext, AwayBriefingPage, bool), ContinuationFailure>;

#[derive(Clone, Copy)]
enum ContinuationFailure {
    Context,
    Page,
    Restart,
}

impl AwayView {
    pub(super) fn start(&mut self, stage: Stage, cx: &mut Context<Self>) {
        let Some(data) = self.data.clone() else {
            return;
        };
        self.briefing_loading = false;
        self.briefing_more_loading = false;
        self.briefing_more_failed = false;
        self.task = Some(cx.spawn(async move |this, cx| {
            Self::run(this, data, Some(stage), cx).await;
        }));
    }

    pub(crate) fn request_mode(&mut self, away: bool, cx: &mut Context<Self>) {
        if self.work != Work::Idle {
            return;
        }
        let Some(policy) = self.policy.clone() else {
            self.status_error =
                Some("Away status is unknown. Refresh Hull before changing it.".to_owned());
            cx.notify();
            return;
        };
        let mode = if away {
            PresenceMode::Away
        } else {
            PresenceMode::Present
        };
        if policy.mode == mode {
            return;
        }
        let interval = match mode {
            PresenceMode::Away => Some(AwayIntervalId::new()),
            PresenceMode::Present => policy.active_interval,
        };
        let failure = match (&self.data, interval) {
            (None, _) => Some("Away status is unavailable until Hull connects."),
            (_, None) => Some("Hull could not record your return. Try turning Away off again."),
            _ => None,
        };
        let (Some(data), Some(interval), None) = (self.data.clone(), interval, failure) else {
            self.status_error = failure.map(str::to_owned);
            cx.notify();
            return;
        };
        let input = SetPresenceInput {
            command_id: CommandId::new(),
            actor: Actor::User,
            expected_revision: policy.revision,
            mode,
            interval: Some(interval),
        };
        self.returning = mode == PresenceMode::Present;
        self.work = Work::UpdatingPresence;
        self.status_error = None;
        cx.notify();
        self.task = Some(cx.spawn(async move |this, cx| {
            let result = data.set_away_presence(input).await;
            if let Err(error) = &result {
                tracing::warn!(%error, "could not change Away mode; refreshing status");
            }
            let returned = if result.is_ok() && mode == PresenceMode::Present {
                data.load_latest_returned_away_interval()
                    .await
                    .ok()
                    .flatten()
                    .filter(|returned| returned.id == interval && returned.ended.is_some())
                    .map(|returned| returned.id)
            } else {
                None
            };
            let failed = result.is_err();
            let next = Self::apply(&this, &data, cx, |view, _| {
                if failed {
                    view.status_error = Some(
                        "Away mode could not be changed. Current status is being refreshed."
                            .to_owned(),
                    );
                }
                if view.returning {
                    view.open_on_return = returned;
                }
                view.work = Work::LoadingPolicy;
                Some(Stage::Policy)
            });
            Self::run(this, data, next, cx).await;
        }));
    }

    pub(super) fn retry(&mut self, cx: &mut Context<Self>) {
        if self.briefing_more_failed && self.next_cursor.is_some() {
            self.load_more(cx);
            return;
        }
        self.focus_done_pending = true;
        self.briefing_failed = self.data.is_none();
        if self.data.is_some() {
            if let Some(interval) = self.interval.as_ref().map(|interval| interval.id) {
                self.briefing_loading = true;
                self.start(Stage::Briefing(interval), cx);
            } else {
                self.returned = Returned::Loading;
                self.start(Stage::Interval, cx);
            }
        }
        cx.notify();
    }

    pub(super) fn load_more(&mut self, cx: &mut Context<Self>) {
        if self.briefing_loading || self.briefing_more_loading {
            return;
        }
        let (Some(data), Some(interval), Some(cursor), Some(context)) = (
            self.data.clone(),
            self.interval.as_ref().map(|interval| interval.id),
            self.next_cursor.clone(),
            self.context.clone(),
        ) else {
            return;
        };
        self.briefing_more_loading = true;
        self.briefing_more_failed = false;
        self.task = Some(cx.spawn(async move |this, cx| {
            let result = Self::read_next_page(&data, interval, context, cursor).await;
            Self::apply(&this, &data, cx, |view, _| {
                view.apply_next_page(result);
                None
            });
        }));
        cx.notify();
    }

    /// Runs one stage at a time on the view; a stale host, or a dropped view, ends the chain.
    async fn run(
        this: WeakEntity<Self>,
        data: RuntimeHostData,
        mut stage: Option<Stage>,
        cx: &mut AsyncApp,
    ) {
        while let Some(current) = stage {
            stage = match current {
                Stage::Policy => {
                    let policy = data
                        .load_away_policy()
                        .await
                        .inspect_err(|error| tracing::warn!(%error, "could not load Away status"))
                        .ok();
                    Self::apply(&this, &data, cx, |view, cx| view.apply_policy(policy, cx))
                }
                Stage::Interval => {
                    let latest = data
                        .load_latest_returned_away_interval()
                        .await
                        .inspect_err(|_| tracing::warn!("could not load the latest Away interval"))
                        .map_err(|_| ());
                    Self::apply(&this, &data, cx, |view, _| view.apply_interval(latest))
                }
                Stage::Briefing(interval) => {
                    let briefing = Self::read_briefing_page(&data, interval).await;
                    Self::apply(&this, &data, cx, |view, cx| {
                        view.apply_briefing(briefing, cx);
                        None
                    })
                }
            };
        }
    }

    fn apply(
        this: &WeakEntity<Self>,
        data: &RuntimeHostData,
        cx: &mut AsyncApp,
        change: impl FnOnce(&mut Self, &mut Context<Self>) -> Option<Stage>,
    ) -> Option<Stage> {
        this.update(cx, |view, cx| {
            if !data.is_accepting_reads() {
                return None;
            }
            let next = change(view, cx);
            cx.notify();
            next
        })
        .ok()
        .flatten()
    }

    async fn read_briefing_page(data: &RuntimeHostData, interval: AwayIntervalId) -> BriefingRead {
        let read = async {
            let context = data.load_away_decision_context().await.map_err(|_| ())?;
            let page = data
                .load_away_briefing_page(context.clone(), interval, None)
                .await
                .map_err(|_| ())?;
            Ok::<_, ()>((context, page))
        };
        read.await
            .inspect_err(|_| tracing::warn!("could not load Away briefing page"))
            .ok()
    }

    async fn read_next_page(
        data: &RuntimeHostData,
        interval: AwayIntervalId,
        previous_context: DecisionReadContext,
        cursor: String,
    ) -> ContinuationRead {
        let context = data
            .load_away_decision_context()
            .await
            .map_err(|_| ContinuationFailure::Context)?;
        let scope_changed = context != previous_context;
        let cursor = (!scope_changed).then_some(cursor);
        let page = data
            .load_away_briefing_page(context.clone(), interval, cursor)
            .await
            .map_err(|_| {
                if scope_changed {
                    ContinuationFailure::Restart
                } else {
                    ContinuationFailure::Page
                }
            })?;
        Ok((context, page, scope_changed))
    }

    fn apply_policy(
        &mut self,
        policy: Option<AwayPolicy>,
        _cx: &mut Context<Self>,
    ) -> Option<Stage> {
        self.work = Work::Idle;
        let Some(policy) = policy else {
            self.cancel_return();
            self.policy = None;
            self.status_error =
                Some("Away status could not load. Try again in a moment.".to_owned());
            return None;
        };
        let present = policy.mode == PresenceMode::Present;
        self.policy = Some(policy);
        self.clear_loaded();
        #[cfg(feature = "offscreen-capture")]
        if crate::offscreen_capture::away::initialize(self, _cx) {
            return None;
        }
        if present {
            self.returned = Returned::Loading;
            self.briefing_failed = false;
            Some(Stage::Interval)
        } else {
            self.cancel_return();
            None
        }
    }

    fn apply_interval(&mut self, latest: Result<Option<AwayInterval>, ()>) -> Option<Stage> {
        self.returned = Returned::Checked;
        match latest {
            Ok(Some(interval)) => {
                if !self.matches_return(&interval) {
                    self.cancel_return();
                }
                let id = interval.id;
                self.interval = Some(interval);
                self.briefing_loading = true;
                Some(Stage::Briefing(id))
            }
            Ok(None) => {
                self.clear_loaded();
                self.cancel_return();
                None
            }
            Err(()) => {
                self.interval = None;
                self.cancel_return();
                self.briefing_failed = true;
                None
            }
        }
    }

    fn apply_briefing(&mut self, briefing: BriefingRead, cx: &mut Context<Self>) {
        self.briefing_loading = false;
        let Some((context, page)) = briefing else {
            self.cancel_return();
            self.briefing_failed = true;
            return;
        };
        self.context = Some(context);
        let hull_core::AwayBriefingPage {
            items, next_cursor, ..
        } = page;
        self.items = items;
        self.next_cursor = next_cursor;
        self.briefing_failed = false;
        #[cfg(feature = "offscreen-capture")]
        if let Some(scenario) = cx
            .try_global::<crate::offscreen_capture::CaptureScenario>()
            .and_then(|scenario| scenario.away)
            .filter(|scenario| {
                matches!(
                    scenario,
                    crate::offscreen_capture::away::Scenario::MoreAvailable
                        | crate::offscreen_capture::away::Scenario::MoreLoading
                        | crate::offscreen_capture::away::Scenario::Partial
                )
            })
        {
            cx.update_global::<crate::offscreen_capture::CaptureScenario, _>(|scenario, _| {
                scenario.away = None
            });
            self.items.truncate(3);
            self.next_cursor = Some("capture-only-cursor".to_owned());
            self.briefing_more_loading =
                scenario == crate::offscreen_capture::away::Scenario::MoreLoading;
            self.briefing_more_failed =
                scenario == crate::offscreen_capture::away::Scenario::Partial;
        }
        self.returning = false;
        if self.open_on_return.take().is_some()
            && (!self.items.is_empty() || self.next_cursor.is_some())
        {
            cx.emit(AwayEvent::ShowBriefing);
        }
    }

    fn apply_next_page(&mut self, result: ContinuationRead) {
        self.briefing_more_loading = false;
        match result {
            Ok((context, page, scope_changed)) => {
                let hull_core::AwayBriefingPage {
                    items, next_cursor, ..
                } = page;
                let had_more = self.next_cursor.is_some();
                let mut first_new_action = None;
                if scope_changed {
                    first_new_action = items
                        .iter()
                        .find_map(|item| Self::action_button_id(item, &self.projects));
                    self.items = items;
                } else {
                    for item in items {
                        if !self.items.iter().any(|loaded| loaded.id == item.id) {
                            if first_new_action.is_none() {
                                first_new_action = Self::action_button_id(&item, &self.projects);
                            }
                            self.items.push(item);
                        }
                    }
                }
                self.context = Some(context);
                self.next_cursor = next_cursor;
                self.briefing_more_failed = false;
                if had_more {
                    if self.next_cursor.is_some() {
                        self.focus_page_control_pending = true;
                    } else {
                        self.focus_page_control_pending = false;
                        self.focus_page_action = first_new_action;
                        self.focus_done_pending = self.focus_page_action.is_none();
                    }
                }
            }
            Err(ContinuationFailure::Page) => {
                self.briefing_more_failed = true;
                self.focus_page_control_pending = true;
            }
            Err(ContinuationFailure::Context | ContinuationFailure::Restart) => {
                self.clear_pages();
                self.briefing_failed = true;
                self.focus_done_pending = true;
            }
        }
    }

    fn action_button_id(item: &BriefingItem, projects: &[ProjectListItem]) -> Option<String> {
        (item.decision.is_some()
            || item.project.is_some_and(|project| {
                super::rendering::project_named(project, projects).is_some()
            }))
        .then(|| item.id.clone())
    }
}
