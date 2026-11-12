use super::*;
#[cfg(feature = "offscreen-capture")]
use gpui::BorrowAppContext as _;
use gpui::{AsyncApp, WeakEntity};
use hull_core::{Actor, AwayBriefing, CommandId, SetPresenceInput};

/// Where a read chain starts; each stage hands the next one its input.
pub(super) enum Stage {
    Policy,
    Interval,
    Briefing(AwayIntervalId, Option<DecisionReadContext>),
}

type BriefingRead = Option<(Option<DecisionReadContext>, AwayBriefing)>;

impl AwayView {
    pub(super) fn start(&mut self, stage: Stage, cx: &mut Context<Self>) {
        let Some(data) = self.data.clone() else {
            return;
        };
        self.briefing_loading = false;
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
                    .filter(|returned| returned.id == interval)
                    .and_then(|returned| {
                        returned.ended.map(|ended| (returned.id, ended.end_cursor))
                    })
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
        self.focus_done_pending = true;
        self.briefing_failed = self.data.is_none();
        if self.data.is_some() {
            if let Some(interval) = self.interval.as_ref().map(|interval| interval.id) {
                self.start(Stage::Briefing(interval, self.context.clone()), cx);
                self.briefing_loading = true;
            } else {
                self.returned = Returned::Loading;
                self.start(Stage::Interval, cx);
            }
        }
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
                Stage::Briefing(interval, context) => {
                    let briefing = Self::read_briefing(&data, interval, context).await;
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

    async fn read_briefing(
        data: &RuntimeHostData,
        interval: AwayIntervalId,
        context: Option<DecisionReadContext>,
    ) -> BriefingRead {
        let read = async {
            let (context, fresh) = match context {
                Some(context) => (context, false),
                None => (
                    data.load_away_decision_context().await.map_err(|_| ())?,
                    true,
                ),
            };
            let briefing = data
                .load_away_briefing(context.clone(), interval)
                .await
                .map_err(|_| ())?;
            Ok::<_, ()>((fresh.then_some(context), briefing))
        };
        read.await
            .inspect_err(|_| tracing::warn!("could not load Away briefing"))
            .ok()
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
                Some(Stage::Briefing(id, self.context.clone()))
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
        let Some((context, briefing)) = briefing else {
            self.cancel_return();
            self.briefing_failed = true;
            return;
        };
        if context.is_some() {
            self.context = context;
        }
        self.items = briefing.items;
        self.briefing_failed = false;
        #[cfg(feature = "offscreen-capture")]
        if cx
            .try_global::<crate::offscreen_capture::CaptureScenario>()
            .is_some_and(|scenario| {
                scenario.away == Some(crate::offscreen_capture::away::Scenario::Partial)
            })
        {
            cx.update_global::<crate::offscreen_capture::CaptureScenario, _>(|scenario, _| {
                scenario.away = None
            });
            self.briefing_failed = true;
        }
        self.returning = false;
        if self.open_on_return.take().is_some() && !self.items.is_empty() {
            cx.emit(AwayEvent::ShowBriefing);
        }
    }
}
