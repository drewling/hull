//! Explicit, warned retries of the selected question's Away triage.
#[cfg(test)]
mod host_tests;
#[cfg(test)]
mod reconcile_tests;
#[cfg(test)]
mod tests;
use super::{CommandId, Context, DecisionId, DecisionsView};
use crate::{
    runtime_data::TriageRetryError,
    theme::{ActiveHullTheme as _, META_SIZE, spacing},
};
use gpui::{div, prelude::*, px};
use gpui_component::{Disableable, Sizable, button::Button};
use hull_core::{
    Actor, AwayTriage, AwayTriageDelivery, AwayTriageExpectation, AwayTriageRetry, MessageId,
    RunState,
};

pub(super) struct DeliveryRead {
    decision: DecisionId,
    message: MessageId,
    result: Option<Result<Option<(MessageId, AwayTriageDelivery)>, ()>>,
}

pub(super) struct RetryState {
    retry: AwayTriageRetry,
    phase: RetryPhase,
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum RetryPhase {
    InFlight,
    Unknown,
    NeedsRefresh,
    Refreshing,
}

fn recorded_delivery_status(delivery: AwayTriageDelivery) -> &'static str {
    match delivery {
        AwayTriageDelivery::Queued => "Last recorded as waiting for Hull; start is not confirmed.",
        AwayTriageDelivery::Admitted {
            state: RunState::Running,
            ..
        } => "Hull’s work was last recorded as running; no answer is confirmed.",
        AwayTriageDelivery::Admitted {
            state: RunState::Interrupted,
            ..
        } => "Hull’s work was last recorded as interrupted; no answer is confirmed.",
        AwayTriageDelivery::Admitted {
            state: RunState::Completed,
            ..
        } => "Hull’s work was last recorded as completed; no answer is confirmed.",
        AwayTriageDelivery::Admitted {
            state: RunState::Failed,
            ..
        } => "Hull’s work was last recorded as failed; no answer is confirmed.",
        AwayTriageDelivery::Admitted {
            state: RunState::Cancelled,
            ..
        } => "Hull’s work was last recorded as cancelled; no answer is confirmed.",
        AwayTriageDelivery::Unknown => {
            "A request for Hull was recorded; receipt can’t be confirmed."
        }
    }
}

impl DecisionsView {
    pub(super) fn refresh_triage_delivery(&mut self, cx: &mut Context<Self>) {
        let Some(snapshot) = self.state.selected() else {
            self.triage_read_task = None;
            self.triage_delivery = None;
            return;
        };
        let Some(AwayTriage::Claimed { message, .. }) = snapshot.away_triage else {
            self.triage_read_task = None;
            self.triage_delivery = None;
            return;
        };
        let decision = snapshot.request.id;
        let project = snapshot.request.scope.project();
        let projects = self.state.authorized_projects.clone();
        let data = self.data.clone();
        self.triage_delivery = Some(DeliveryRead {
            decision,
            message,
            result: None,
        });
        self.triage_read_task = Some(cx.spawn(async move |this, cx| {
            let result = data.load_triage_delivery(projects, project, decision).await.map_err(|_| ());
            // A closed view no longer needs the result.
            this.update(cx, |this, cx| {
                let current = this.state.selected().is_some_and(|snapshot| {
                    snapshot.request.id == decision && matches!(snapshot.away_triage, Some(AwayTriage::Claimed { message: current, .. }) if current == message)
                });
                if current {
                    this.triage_delivery = Some(DeliveryRead { decision, message, result: Some(result) });
                    this.triage_read_task = None;
                    cx.notify();
                }
            }).ok();
        }));
    }

    pub(super) fn triage_status(&self, snapshot: &hull_core::DecisionSnapshot) -> &'static str {
        match snapshot.away_triage {
            None => "Hull’s review of this question isn’t confirmed.",
            Some(AwayTriage::Ready) => {
                "Ready for Hull to review when Away; delivery can’t be confirmed."
            }
            Some(AwayTriage::Claimed { message, .. }) => {
                let Some(read) = self
                    .triage_delivery
                    .as_ref()
                    .filter(|read| read.decision == snapshot.request.id && read.message == message)
                else {
                    return "Checking the last recorded triage status…";
                };
                match read.result.as_ref() {
                    None => "Checking the last recorded triage status…",
                    Some(Ok(Some((observed, delivery)))) if *observed == message => {
                        recorded_delivery_status(*delivery)
                    }
                    Some(Ok(_)) => "A request for Hull was recorded; receipt can’t be confirmed.",
                    Some(Err(())) => "Could not load the last recorded triage status.",
                }
            }
        }
    }

    pub(super) fn render_triage_retry(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let snapshot = self.state.selected()?;
        if !self.state.can_answer()
            || snapshot.request.current_holder() != Some(Actor::User)
            || matches!(snapshot.away_triage, Some(AwayTriage::Ready))
        {
            return None;
        }
        let pending = self.triage_retries.get(&snapshot.request.id);
        let label = match pending.map(|state| state.phase) {
            Some(RetryPhase::InFlight) => "Asking Hull…",
            Some(RetryPhase::Unknown) => "Retry same request",
            Some(RetryPhase::NeedsRefresh) => "Refresh question",
            Some(RetryPhase::Refreshing) => "Refreshing…",
            None => "Ask Hull again",
        };
        let theme = cx.hull_theme();
        Some(div().w_full().px(px(spacing::LG)).pb(px(spacing::LG)).child(
            div().w_full().flex().flex_col().items_start().gap(px(spacing::SM)).p(px(spacing::SM))
                .rounded(px(crate::theme::SURFACE_RADIUS)).border_1().border_color(theme.border).bg(theme.raised)
                .child(div().w_full().text_size(px(META_SIZE)).text_color(theme.text_muted)
                    .child("An earlier attempt may still be running or may already have acted. Asking again starts a new attempt."))
                .when(pending.is_some_and(|state| state.phase == RetryPhase::Unknown), |panel| panel.child(
                    div().text_size(px(META_SIZE)).text_color(theme.text_muted).child("Couldn’t confirm the request. Retry sends the same command.")))
                .when(pending.is_some_and(|state| state.phase == RetryPhase::NeedsRefresh), |panel| panel.child(
                    div().text_size(px(META_SIZE)).text_color(theme.text_muted).child("This question changed. Refresh it before asking again.")))
                .child(Button::new("ask-hull-again").label(label).small().outline()
                    .disabled(self.triage_retry_task.is_some() || pending.is_some_and(|state| state.phase == RetryPhase::Refreshing) || self.confirmation.is_some() || self.state.answer_in_flight)
                    .on_click(cx.listener(|this, _, _, cx| this.retry_selected_triage(cx)))),
        ).into_any_element())
    }

    pub(super) fn finish_triage_refresh(&mut self, decision: DecisionId, success: bool) {
        if let Some(state) = self.triage_retries.get_mut(&decision)
            && state.phase == RetryPhase::Refreshing
        {
            if success {
                self.triage_retries.remove(&decision);
            } else {
                state.phase = RetryPhase::NeedsRefresh;
            }
        }
    }

    fn retry_selected_triage(&mut self, cx: &mut Context<Self>) {
        if self.triage_retry_task.is_some()
            || !self.state.can_answer()
            || self.confirmation.is_some()
            || self.state.answer_in_flight
        {
            return;
        }
        let Some(snapshot) = self.state.selected().cloned() else {
            return;
        };
        if snapshot.request.current_holder() != Some(Actor::User) {
            return;
        }
        let expected = match snapshot.away_triage {
            None => AwayTriageExpectation::Unattributed,
            Some(AwayTriage::Claimed { message, .. }) => AwayTriageExpectation::Claimed { message },
            Some(AwayTriage::Ready) => return,
        };
        let decision = snapshot.request.id;
        if let Some(state) = self.triage_retries.get_mut(&decision) {
            if state.phase == RetryPhase::Refreshing {
                return;
            }
            if state.phase == RetryPhase::NeedsRefresh {
                state.phase = RetryPhase::Refreshing;
                self.reconcile_decision(&snapshot, cx);
                cx.notify();
                return;
            }
        }
        let project = snapshot.request.scope.project();
        let projects = self.state.authorized_projects.clone();
        let entry = self
            .triage_retries
            .entry(decision)
            .or_insert_with(|| RetryState {
                retry: AwayTriageRetry {
                    command: CommandId::new(),
                    expected_revision: snapshot.request.revision,
                    expected,
                },
                phase: RetryPhase::InFlight,
            });
        entry.phase = RetryPhase::InFlight;
        let retry = entry.retry;
        let data = self.data.clone();
        self.triage_retry_task = Some(cx.spawn(async move |this, cx| {
            let result = data
                .retry_away_triage(projects, project, decision, retry)
                .await;
            // The Runtime write continues independently if the view is closed.
            this.update(cx, |this, cx| {
                this.finish_triage_retry(decision, result, cx);
            })
            .ok();
        }));
        cx.notify();
    }

    fn finish_triage_retry(
        &mut self,
        decision: DecisionId,
        result: Result<MessageId, TriageRetryError>,
        cx: &mut Context<Self>,
    ) {
        self.triage_retry_task = None;
        match result {
            Ok(_) => {
                self.triage_retries.remove(&decision);
                if let Some(snapshot) = self
                    .state
                    .selected()
                    .filter(|snapshot| snapshot.request.id == decision)
                    .cloned()
                {
                    self.reconcile_decision(&snapshot, cx);
                }
            }
            Err(error) => {
                if let Some(state) = self.triage_retries.get_mut(&decision) {
                    state.phase = match error {
                        TriageRetryError::Unknown => RetryPhase::Unknown,
                        TriageRetryError::RefreshRequired => RetryPhase::NeedsRefresh,
                    };
                }
            }
        }
        cx.notify();
    }
}
