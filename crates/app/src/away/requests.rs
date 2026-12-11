use super::*;
use gpui::{AsyncApp, WeakEntity};
use hull_core::{Actor, AwayBriefingPage, SetPresenceInput};

/// Where a read chain starts; each stage hands the next one its input.
pub(super) enum Stage {
    Policy,
    RetryPolicy,
    Interval,
    Briefing(AwayIntervalId),
    More(AwayIntervalId, String),
}

impl AwayView {
    pub(super) fn start(&mut self, stage: Stage, cx: &mut Context<Self>) {
        let Some(data) = self.data.clone() else {
            return;
        };
        self.briefing_loading = false;
        self.page_loading = false;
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
            actor: Actor::User,
            expected_revision: policy.revision,
            mode,
            interval: Some(interval),
        };
        self.returning = mode == PresenceMode::Present;
        self.page_loading = false;
        self.work = Work::UpdatingPresence;
        self.status_error = None;
        cx.notify();
        self.task = Some(cx.spawn(async move |this, cx| {
            let result = data.set_away_presence(input).await;
            if let Err(error) = &result {
                tracing::warn!(%error, "could not change Away mode; refreshing status");
            }
            let returned = (result.is_ok() && mode == PresenceMode::Present).then_some(interval);
            let failed = result.is_err();
            let next = Self::apply(&this, &data, cx, |view, _| {
                if failed {
                    view.status_error = Some(
                        "Couldn’t confirm the Away change. Checking current status…".to_owned(),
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

    pub(super) fn can_retry_policy(&self) -> bool {
        self.data.is_some()
            && self.policy.is_none()
            && self.work == Work::Idle
            && self.returned != Returned::Loading
            && !self.briefing_loading
    }

    pub(super) fn retry_policy(&mut self, cx: &mut Context<Self>) {
        if self.can_retry_policy() {
            self.work = Work::LoadingPolicy;
            self.status_error = Some("Checking current Away status…".to_owned());
            self.start(Stage::RetryPolicy, cx);
            cx.notify();
        }
    }

    pub(super) fn can_retry_briefing(&self) -> bool {
        self.briefing_failure.is_some()
            && self.work == Work::Idle
            && !self.briefing_loading
            && self.returned != Returned::Loading
            && self.data.is_some()
    }

    pub(crate) fn retry(&mut self, failure: &Rc<()>, cx: &mut Context<Self>) -> bool {
        if !self.can_retry_briefing()
            || !self
                .briefing_failure
                .as_ref()
                .is_some_and(|live| Rc::ptr_eq(live, failure))
        {
            return false;
        }
        self.load_briefing(cx);
        true
    }

    pub(super) fn load_briefing(&mut self, cx: &mut Context<Self>) {
        self.focus_done_pending = true;
        self.briefing_failure = self.data.is_none().then(|| Rc::new(()));
        if self.data.is_some() {
            if let Some(interval) = self.interval.as_ref().map(|interval| interval.id) {
                self.start(Stage::Briefing(interval), cx);
                self.briefing_loading = true;
            } else {
                self.returned = Returned::Loading;
                self.start(Stage::Interval, cx);
            }
        }
        cx.notify();
    }

    pub(super) fn load_more(
        &mut self,
        interval: AwayIntervalId,
        cursor: &str,
        cx: &mut Context<Self>,
    ) {
        if self.data.is_none()
            || self.work != Work::Idle
            || self.briefing_loading
            || self.page_loading
            || self.interval.as_ref().map(|value| value.id) != Some(interval)
            || self.next_cursor.as_deref() != Some(cursor)
        {
            return;
        }
        self.page_failure = None;
        self.page_failure_dismissed = false;
        self.page_refresh_required = false;
        self.page_first_new = None;
        self.start(Stage::More(interval, cursor.to_owned()), cx);
        self.page_loading = true;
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
                Stage::Policy | Stage::RetryPolicy => {
                    let policy = data
                        .load_away_policy()
                        .await
                        .inspect_err(|error| tracing::warn!(%error, "could not load Away status"))
                        .ok();
                    Self::apply(&this, &data, cx, |view, cx| {
                        view.apply_policy(policy, matches!(current, Stage::RetryPolicy), cx)
                    })
                }
                Stage::Interval => {
                    let latest = data
                        .load_latest_returned_away_interval()
                        .await
                        .inspect_err(|_| tracing::warn!("could not load the latest Away interval"))
                        .map_err(|_| ());
                    Self::apply(&this, &data, cx, |view, cx| view.apply_interval(latest, cx))
                }
                Stage::Briefing(interval) => {
                    let briefing = data
                        .load_away_briefing_page(interval, None)
                        .await
                        .inspect_err(|error| tracing::warn!(%error, "could not load Away briefing"))
                        .ok();
                    Self::apply(&this, &data, cx, |view, cx| {
                        view.apply_briefing(briefing, cx);
                        None
                    })
                }
                Stage::More(interval, cursor) => {
                    let page = data
                        .load_away_briefing_page(interval, Some(cursor.clone()))
                        .await
                        .inspect_err(
                            |error| tracing::warn!(%error, "could not load more Away briefing"),
                        );
                    let invalid_cursor = matches!(
                        &page,
                        Err(crate::runtime_data::ProjectLoadError::Runtime(error))
                            if error.store_error_kind()
                                == Some(hull_runtime::RuntimeStoreErrorKind::InvalidContinuationCursor)
                    );
                    let page = page.ok();
                    Self::apply(&this, &data, cx, |view, cx| {
                        if view.page_loading
                            && view.interval.as_ref().map(|value| value.id) == Some(interval)
                            && view.next_cursor.as_deref() == Some(cursor.as_str())
                        {
                            view.page_loading = false;
                            if let Some(page) = page.filter(|page| page.interval == interval) {
                                view.page_first_new =
                                    page.items.first().map(|item| item.id.clone());
                                view.items.extend(page.items);
                                view.next_cursor = page.next_cursor;
                                view.page_identity = Rc::new(());
                            } else {
                                let failure = Rc::new(());
                                view.page_failure = Some(failure.clone());
                                view.page_failure_dismissed = false;
                                view.page_refresh_required = invalid_cursor;
                                cx.emit(AwayEvent::BriefingPageFailed(failure));
                            }
                        }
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

    fn apply_policy(
        &mut self,
        policy: Option<AwayPolicy>,
        retrying: bool,
        _cx: &mut Context<Self>,
    ) -> Option<Stage> {
        self.work = Work::Idle;
        let Some(policy) = policy else {
            self.cancel_return();
            self.policy = None;
            if self.returned == Returned::Loading {
                self.returned = Returned::Unchecked;
            }
            self.briefing_loading = false;
            self.status_error = Some("Couldn’t load Away status.".to_owned());
            return None;
        };
        let present = policy.mode == PresenceMode::Present;
        self.policy = Some(policy);
        self.status_error = None;
        if retrying && (self.interval.is_some() || self.briefing_failure.is_some()) {
            return None;
        }
        if self.interval.is_some() {
            self.briefing_failure = None;
        }
        self.clear_loaded();
        #[cfg(feature = "offscreen-capture")]
        if crate::offscreen_capture::away::initialize(self, _cx) {
            return None;
        }
        if present {
            self.returned = Returned::Loading;
            self.briefing_failure = None;
            Some(Stage::Interval)
        } else {
            self.cancel_return();
            None
        }
    }

    fn apply_interval(
        &mut self,
        latest: Result<Option<AwayInterval>, ()>,
        cx: &mut Context<Self>,
    ) -> Option<Stage> {
        self.returned = Returned::Checked;
        let dismissed = cx
            .try_global::<crate::voice_preferences::VoicePreferences>()
            .and_then(|preferences| preferences.dismissed_away_briefing.clone());
        // A cleared briefing loads as no briefing.
        let latest = latest
            .map(|latest| latest.filter(|interval| dismissed != Some(interval.id.to_string())));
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
                self.fail_briefing(cx);
                None
            }
        }
    }

    fn apply_briefing(&mut self, briefing: Option<AwayBriefingPage>, cx: &mut Context<Self>) {
        self.briefing_loading = false;
        let Some(briefing) = briefing else {
            self.cancel_return();
            self.fail_briefing(cx);
            return;
        };
        self.briefing_loaded = true;
        self.items = briefing.items;
        self.next_cursor = briefing.next_cursor;
        self.page_identity = Rc::new(());
        self.page_failure = None;
        self.page_refresh_required = false;
        self.page_first_new = None;
        self.briefing_failure = None;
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
            self.fail_briefing(cx);
        }
        self.returning = false;
        if self.open_on_return.take().is_some()
            && (!self.items.is_empty() || self.next_cursor.is_some())
        {
            cx.emit(AwayEvent::ShowBriefing);
        }
    }
}
