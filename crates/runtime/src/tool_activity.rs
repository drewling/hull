mod call_events;

pub use call_events::{ToolCallActivityEvent, ToolCallActivityOutcome, ToolCallActivityStage};

use hull_core::{AttemptId, EffectId, RunId, ToolCallId};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, Weak},
};
use tokio::sync::{broadcast, watch};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ToolActivityPhase {
    /// The run is observed and no tool invocation is active yet.
    Pending,
    /// At least one authorized tool invocation is active.
    Active,
    /// The run reached a terminal outcome.
    Finished,
}

/// Redacted, authoritative tool activity for one run generation.
///
/// This intentionally contains no tool identity, arguments, results, paths, or errors.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ToolActivitySnapshot {
    pub run: RunId,
    pub attempt: AttemptId,
    pub sequence: u64,
    pub active_call_count: usize,
    pub phase: ToolActivityPhase,
}

struct ActivityState {
    snapshot: ToolActivitySnapshot,
    active_calls: HashMap<ToolCallId, usize>,
}

struct ActivitySession {
    sender: watch::Sender<ToolActivitySnapshot>,
    call_events: call_events::CallEventFeed,
    state: Mutex<ActivityState>,
}

impl ActivitySession {
    fn new(run: RunId, attempt: AttemptId) -> Self {
        let snapshot = ToolActivitySnapshot {
            run,
            attempt,
            sequence: 0,
            active_call_count: 0,
            phase: ToolActivityPhase::Pending,
        };
        let (sender, _) = watch::channel(snapshot.clone());
        Self {
            sender,
            call_events: call_events::CallEventFeed::new(run),
            state: Mutex::new(ActivityState {
                snapshot,
                active_calls: HashMap::new(),
            }),
        }
    }

    fn begin(&self, attempt: AttemptId, call: ToolCallId) {
        let mut state = lock_state(&self.state);
        if state.snapshot.phase == ToolActivityPhase::Finished {
            return;
        }
        if state.snapshot.attempt != attempt {
            state.snapshot.attempt = attempt;
            state.active_calls.clear();
            self.call_events.clear();
            state.snapshot.active_call_count = 0;
            state.snapshot.phase = ToolActivityPhase::Pending;
            publish(&self.sender, &mut state.snapshot);
        }
        let owners = state.active_calls.entry(call).or_default();
        *owners += 1;
        if *owners > 1 {
            return;
        }
        state.snapshot.active_call_count = state.active_calls.len();
        state.snapshot.phase = ToolActivityPhase::Active;
        publish(&self.sender, &mut state.snapshot);
    }

    fn set_attempt(&self, attempt: AttemptId) {
        let mut state = lock_state(&self.state);
        if state.snapshot.phase == ToolActivityPhase::Finished || state.snapshot.attempt == attempt
        {
            return;
        }
        state.snapshot.attempt = attempt;
        state.active_calls.clear();
        state.snapshot.active_call_count = 0;
        state.snapshot.phase = ToolActivityPhase::Pending;
        publish(&self.sender, &mut state.snapshot);
        self.call_events.clear();
    }

    fn end(&self, attempt: AttemptId, call: ToolCallId) {
        let mut state = lock_state(&self.state);
        if state.snapshot.phase == ToolActivityPhase::Finished || state.snapshot.attempt != attempt
        {
            return;
        }
        let Some(owners) = state.active_calls.get_mut(&call) else {
            return;
        };
        if *owners > 1 {
            *owners -= 1;
            return;
        }
        state.active_calls.remove(&call);
        state.snapshot.active_call_count = state.active_calls.len();
        state.snapshot.phase = if state.active_calls.is_empty() {
            ToolActivityPhase::Pending
        } else {
            ToolActivityPhase::Active
        };
        publish(&self.sender, &mut state.snapshot);
    }

    fn finish(&self) {
        let mut state = lock_state(&self.state);
        if state.snapshot.phase == ToolActivityPhase::Finished {
            return;
        }
        state.active_calls.clear();
        self.call_events.clear();
        state.snapshot.active_call_count = 0;
        state.snapshot.phase = ToolActivityPhase::Finished;
        publish(&self.sender, &mut state.snapshot);
    }

    fn publish_call_event(
        &self,
        attempt: AttemptId,
        call: ToolCallId,
        effect: Option<EffectId>,
        stage: ToolCallActivityStage,
    ) {
        let activity_state = lock_state(&self.state);
        if activity_state.snapshot.phase == ToolActivityPhase::Finished
            || activity_state.snapshot.attempt != attempt
        {
            return;
        }
        self.call_events.publish(attempt, call, effect, stage);
    }

    fn publish_reconcile_required(&self, attempt: AttemptId, call: ToolCallId) {
        let state = lock_state(&self.state);
        if state.snapshot.phase == ToolActivityPhase::Finished || state.snapshot.attempt != attempt
        {
            return;
        }
        self.call_events.publish_reconcile_required(attempt, call);
    }
}

fn lock_state(state: &Mutex<ActivityState>) -> std::sync::MutexGuard<'_, ActivityState> {
    state
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn publish(sender: &watch::Sender<ToolActivitySnapshot>, snapshot: &mut ToolActivitySnapshot) {
    snapshot.sequence = snapshot.sequence.saturating_add(1);
    sender.send_replace(snapshot.clone());
}

/// A pre-submit watch and bounded call-event subscription. Dropping it unregisters the observer.
pub struct ToolActivitySubscription {
    run: RunId,
    session: Weak<ActivitySession>,
    receiver: watch::Receiver<ToolActivitySnapshot>,
    call_event_receiver: broadcast::Receiver<ToolCallActivityEvent>,
    registry: Weak<ToolActivityRegistry>,
}

impl ToolActivitySubscription {
    #[must_use]
    pub fn receiver_mut(&mut self) -> &mut watch::Receiver<ToolActivitySnapshot> {
        &mut self.receiver
    }

    /// Receives bounded per-call lifecycle events. On `Lagged`, reconcile durable history before
    /// applying later events. A closed feed does not mean the call was not dispatched.
    #[must_use]
    pub fn call_events_mut(&mut self) -> &mut broadcast::Receiver<ToolCallActivityEvent> {
        &mut self.call_event_receiver
    }

    #[must_use]
    pub fn snapshot(&self) -> ToolActivitySnapshot {
        self.receiver.borrow().clone()
    }
}

impl Drop for ToolActivitySubscription {
    fn drop(&mut self) {
        if let (Some(registry), Some(session)) = (self.registry.upgrade(), self.session.upgrade()) {
            registry.unregister(self.run, &session);
        }
    }
}

#[derive(Default)]
pub(crate) struct ToolActivityRegistry {
    sessions: Mutex<HashMap<RunId, Arc<ActivitySession>>>,
}

impl ToolActivityRegistry {
    pub(crate) fn prepare(
        self: &Arc<Self>,
        run: RunId,
        attempt: AttemptId,
    ) -> Option<ToolActivitySubscription> {
        let mut sessions = self
            .sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if sessions.contains_key(&run) {
            return None;
        }
        let session = Arc::new(ActivitySession::new(run, attempt));
        sessions.insert(run, session.clone());
        let receiver = session.sender.subscribe();
        let call_event_receiver = session.call_events.subscribe();
        Some(ToolActivitySubscription {
            run,
            session: Arc::downgrade(&session),
            receiver,
            call_event_receiver,
            registry: Arc::downgrade(self),
        })
    }

    pub(crate) fn publish_call_event(
        &self,
        run: RunId,
        attempt: AttemptId,
        call: ToolCallId,
        effect: Option<EffectId>,
        stage: ToolCallActivityStage,
    ) {
        let session = self
            .sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(&run)
            .cloned();
        if let Some(session) = session {
            session.publish_call_event(attempt, call, effect, stage);
        }
    }

    pub(crate) fn publish_reconcile_required(
        &self,
        run: RunId,
        attempt: AttemptId,
        call: ToolCallId,
    ) {
        let session = self
            .sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(&run)
            .cloned();
        if let Some(session) = session {
            session.publish_reconcile_required(attempt, call);
        }
    }

    pub(crate) fn begin(
        &self,
        run: RunId,
        attempt: AttemptId,
        call: ToolCallId,
    ) -> Option<ToolActivityGuard> {
        let session = self
            .sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(&run)
            .cloned()?;
        session.begin(attempt, call);
        Some(ToolActivityGuard {
            session,
            attempt,
            call,
        })
    }

    pub(crate) fn set_attempt(&self, run: RunId, attempt: AttemptId) {
        let session = self
            .sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(&run)
            .cloned();
        if let Some(session) = session {
            session.set_attempt(attempt);
        }
    }

    pub(crate) fn finish(&self, run: RunId) {
        let session = self
            .sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&run);
        if let Some(session) = session {
            session.finish();
        }
    }

    fn unregister(&self, run: RunId, session: &Arc<ActivitySession>) {
        let mut sessions = self
            .sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let is_same = sessions
            .get(&run)
            .is_some_and(|registered| Arc::ptr_eq(registered, session));
        if is_same {
            sessions.remove(&run);
        }
    }

    pub(crate) fn finish_guard(self: &Arc<Self>, run: RunId) -> ToolActivityRunGuard {
        ToolActivityRunGuard {
            registry: self.clone(),
            run,
        }
    }
}

pub(crate) struct ToolActivityGuard {
    session: Arc<ActivitySession>,
    attempt: AttemptId,
    call: ToolCallId,
}

impl Drop for ToolActivityGuard {
    fn drop(&mut self) {
        self.session.end(self.attempt, self.call);
    }
}

pub(crate) struct ToolActivityRunGuard {
    registry: Arc<ToolActivityRegistry>,
    run: RunId,
}

impl Drop for ToolActivityRunGuard {
    fn drop(&mut self) {
        self.registry.finish(self.run);
    }
}

#[cfg(test)]
mod tests {
    use super::{
        ToolActivityPhase, ToolActivityRegistry, ToolCallActivityOutcome, ToolCallActivityStage,
        call_events::TOOL_CALL_EVENT_CAPACITY,
    };
    use hull_core::{AttemptId, EffectId, RunId, ToolCallId};
    use std::sync::Arc;

    #[test]
    fn snapshots_track_overlapping_calls_attempt_changes_and_terminal_state() {
        let registry = Arc::new(ToolActivityRegistry::default());
        let run = RunId::new();
        let attempt = AttemptId::new();
        let subscription = registry.prepare(run, attempt).expect("new run observer");
        assert_eq!(subscription.snapshot().phase, ToolActivityPhase::Pending);
        assert_eq!(subscription.snapshot().active_call_count, 0);

        let first_call = ToolCallId::new();
        let second_call = ToolCallId::new();
        let first = registry
            .begin(run, attempt, first_call)
            .expect("first call");
        let second = registry
            .begin(run, attempt, second_call)
            .expect("second call");
        let duplicate = registry
            .begin(run, attempt, second_call)
            .expect("duplicate notification for the same call");
        assert_eq!(subscription.snapshot().active_call_count, 2);
        drop(first);
        assert_eq!(subscription.snapshot().active_call_count, 1);
        drop(second);
        assert_eq!(subscription.snapshot().active_call_count, 1);
        drop(duplicate);
        assert_eq!(subscription.snapshot().active_call_count, 0);

        let next_attempt = AttemptId::new();
        let next_call = ToolCallId::new();
        let sequence_before_attempt = subscription.snapshot().sequence;
        let next = registry
            .begin(run, next_attempt, next_call)
            .expect("fallback attempt call");
        let reset = subscription.snapshot();
        assert_eq!(reset.attempt, next_attempt);
        assert_eq!(reset.phase, ToolActivityPhase::Active);
        assert_eq!(reset.active_call_count, 1);
        assert_eq!(
            reset.sequence,
            sequence_before_attempt + 2,
            "attempt change publishes Pending then Active"
        );

        drop(next);
        assert_eq!(subscription.snapshot().phase, ToolActivityPhase::Pending);
        let final_attempt = AttemptId::new();
        registry.set_attempt(run, final_attempt);
        let transitioned = subscription.snapshot();
        assert_eq!(transitioned.attempt, final_attempt);
        assert_eq!(transitioned.phase, ToolActivityPhase::Pending);
        assert_eq!(transitioned.active_call_count, 0);
        registry.finish(run);
        let finished = subscription.snapshot();
        assert_eq!(finished.phase, ToolActivityPhase::Finished);
        assert_eq!(finished.active_call_count, 0);
        assert!(
            registry
                .begin(run, next_attempt, ToolCallId::new())
                .is_none()
        );
    }

    #[test]
    fn dropping_subscription_unregisters_an_unsubmitted_run() {
        let registry = Arc::new(ToolActivityRegistry::default());
        let run = RunId::new();
        let subscription = registry
            .prepare(run, AttemptId::new())
            .expect("new run observer");
        drop(subscription);
        assert!(
            registry
                .begin(run, AttemptId::new(), ToolCallId::new())
                .is_none()
        );
    }

    #[tokio::test]
    async fn runtime_owner_drop_closes_activity_receiver() {
        let registry = Arc::new(ToolActivityRegistry::default());
        let mut subscription = registry
            .prepare(RunId::new(), AttemptId::new())
            .expect("new run observer");
        drop(registry);
        assert!(subscription.receiver_mut().changed().await.is_err());
    }

    #[test]
    fn reconciliation_requires_admission_and_preserves_effect_identity() {
        let registry = Arc::new(ToolActivityRegistry::default());
        let run = RunId::new();
        let attempt = AttemptId::new();
        let mut subscription = registry.prepare(run, attempt).expect("new observer");
        let call = ToolCallId::new();
        let effect = EffectId::new();

        registry.publish_reconcile_required(run, attempt, call);
        assert!(matches!(
            subscription.call_events_mut().try_recv(),
            Err(tokio::sync::broadcast::error::TryRecvError::Empty)
        ));

        registry.publish_call_event(
            run,
            attempt,
            call,
            Some(effect),
            ToolCallActivityStage::DispatchAdmitted,
        );
        registry.publish_reconcile_required(run, attempt, call);
        let admitted = subscription
            .call_events_mut()
            .try_recv()
            .expect("admission event arrives");
        let reconcile = subscription
            .call_events_mut()
            .try_recv()
            .expect("post-admission reconciliation event arrives");
        assert_eq!(admitted.stage, ToolCallActivityStage::DispatchAdmitted);
        assert_eq!(reconcile.stage, ToolCallActivityStage::ReconcileRequired);
        assert_eq!(reconcile.effect, Some(effect));
        assert!(reconcile.sequence > admitted.sequence);
    }

    #[test]
    fn ambiguous_admission_stays_explicit_through_durable_unknown_settlement() {
        let registry = Arc::new(ToolActivityRegistry::default());
        let run = RunId::new();
        let attempt = AttemptId::new();
        let mut subscription = registry.prepare(run, attempt).expect("new observer");
        let call = ToolCallId::new();
        let effect = EffectId::new();

        registry.publish_call_event(
            run,
            attempt,
            call,
            Some(effect),
            ToolCallActivityStage::AdmissionUncertain,
        );
        registry.publish_call_event(
            run,
            attempt,
            call,
            Some(effect),
            ToolCallActivityStage::Settled(ToolCallActivityOutcome::Unknown),
        );

        let uncertain = subscription
            .call_events_mut()
            .try_recv()
            .expect("ambiguous admission is visible");
        let settled = subscription
            .call_events_mut()
            .try_recv()
            .expect("durable unknown settlement is visible");
        assert_eq!(uncertain.stage, ToolCallActivityStage::AdmissionUncertain);
        assert_eq!(uncertain.effect, Some(effect));
        assert_eq!(
            settled.stage,
            ToolCallActivityStage::Settled(ToolCallActivityOutcome::Unknown)
        );
        assert_eq!(settled.effect, Some(effect));
        assert!(settled.sequence > uncertain.sequence);
    }

    #[test]
    fn ambiguous_admission_without_settlement_requires_reconciliation() {
        let registry = Arc::new(ToolActivityRegistry::default());
        let run = RunId::new();
        let attempt = AttemptId::new();
        let mut subscription = registry.prepare(run, attempt).expect("new observer");
        let call = ToolCallId::new();
        let effect = EffectId::new();

        registry.publish_call_event(
            run,
            attempt,
            call,
            Some(effect),
            ToolCallActivityStage::AdmissionUncertain,
        );
        registry.publish_reconcile_required(run, attempt, call);

        let uncertain = subscription
            .call_events_mut()
            .try_recv()
            .expect("ambiguous admission is visible");
        let reconcile = subscription
            .call_events_mut()
            .try_recv()
            .expect("missing settlement requires reconciliation");
        assert_eq!(uncertain.stage, ToolCallActivityStage::AdmissionUncertain);
        assert_eq!(reconcile.stage, ToolCallActivityStage::ReconcileRequired);
        assert_eq!(uncertain.effect, Some(effect));
        assert_eq!(reconcile.effect, Some(effect));
        assert!(reconcile.sequence > uncertain.sequence);
    }

    #[test]
    fn durable_pre_dispatch_result_is_not_reported_as_effect_settlement() {
        let registry = Arc::new(ToolActivityRegistry::default());
        let run = RunId::new();
        let attempt = AttemptId::new();
        let mut subscription = registry.prepare(run, attempt).expect("new observer");
        let call = ToolCallId::new();

        registry.publish_call_event(
            run,
            attempt,
            call,
            Some(EffectId::new()),
            ToolCallActivityStage::Settled(ToolCallActivityOutcome::Denied),
        );

        let event = subscription
            .call_events_mut()
            .try_recv()
            .expect("durable denial is visible");
        assert_eq!(
            event.stage,
            ToolCallActivityStage::NotDispatched(ToolCallActivityOutcome::Denied)
        );
        assert_eq!(event.effect, None);
    }

    #[test]
    fn lagged_call_feed_reports_a_gap_instead_of_silently_skipping_events() {
        let registry = Arc::new(ToolActivityRegistry::default());
        let run = RunId::new();
        let attempt = AttemptId::new();
        let mut subscription = registry.prepare(run, attempt).expect("new observer");

        for _ in 0..=TOOL_CALL_EVENT_CAPACITY {
            registry.publish_call_event(
                run,
                attempt,
                ToolCallId::new(),
                None,
                ToolCallActivityStage::Proposed,
            );
        }

        assert!(matches!(
            subscription.call_events_mut().try_recv(),
            Err(tokio::sync::broadcast::error::TryRecvError::Lagged(1))
        ));
        let next = subscription
            .call_events_mut()
            .try_recv()
            .expect("consumer can continue after detecting the gap");
        assert_eq!(next.sequence, 2);
    }

    #[test]
    fn stale_attempt_call_events_are_filtered_after_attempt_change() {
        let registry = Arc::new(ToolActivityRegistry::default());
        let run = RunId::new();
        let first_attempt = AttemptId::new();
        let next_attempt = AttemptId::new();
        let mut subscription = registry.prepare(run, first_attempt).expect("new observer");
        let stale_call = ToolCallId::new();
        let current_call = ToolCallId::new();

        registry.set_attempt(run, next_attempt);
        registry.publish_call_event(
            run,
            first_attempt,
            stale_call,
            None,
            ToolCallActivityStage::Proposed,
        );
        assert!(matches!(
            subscription.call_events_mut().try_recv(),
            Err(tokio::sync::broadcast::error::TryRecvError::Empty)
        ));

        registry.publish_call_event(
            run,
            next_attempt,
            current_call,
            None,
            ToolCallActivityStage::Proposed,
        );
        let event = subscription
            .call_events_mut()
            .try_recv()
            .expect("current attempt event arrives");
        assert_eq!(event.attempt, next_attempt);
        assert_eq!(event.call, current_call);
        assert_eq!(event.sequence, 1);
    }

    #[test]
    fn concurrent_call_events_share_one_monotonic_run_sequence() {
        let registry = Arc::new(ToolActivityRegistry::default());
        let run = RunId::new();
        let attempt = AttemptId::new();
        let mut subscription = registry.prepare(run, attempt).expect("new observer");
        let calls = [ToolCallId::new(), ToolCallId::new()];
        let effects = [EffectId::new(), EffectId::new()];

        std::thread::scope(|scope| {
            for (call, effect) in calls.into_iter().zip(effects) {
                let registry = registry.clone();
                scope.spawn(move || {
                    registry.publish_call_event(
                        run,
                        attempt,
                        call,
                        None,
                        ToolCallActivityStage::Proposed,
                    );
                    registry.publish_call_event(
                        run,
                        attempt,
                        call,
                        Some(effect),
                        ToolCallActivityStage::DispatchAdmitted,
                    );
                    registry.publish_call_event(
                        run,
                        attempt,
                        call,
                        Some(effect),
                        ToolCallActivityStage::Settled(ToolCallActivityOutcome::Success),
                    );
                });
            }
        });

        let events = (0..6)
            .map(|_| {
                subscription
                    .call_events_mut()
                    .try_recv()
                    .expect("all concurrent events fit in the bounded feed")
            })
            .collect::<Vec<_>>();
        assert_eq!(
            events
                .iter()
                .map(|event| event.sequence)
                .collect::<Vec<_>>(),
            (1..=6).collect::<Vec<_>>()
        );
        for call in calls {
            let call_events = events
                .iter()
                .filter(|event| event.call == call)
                .collect::<Vec<_>>();
            assert_eq!(call_events.len(), 3);
            assert_eq!(call_events[0].stage, ToolCallActivityStage::Proposed);
            assert_eq!(
                call_events[1].stage,
                ToolCallActivityStage::DispatchAdmitted
            );
            assert_eq!(
                call_events[2].stage,
                ToolCallActivityStage::Settled(ToolCallActivityOutcome::Success)
            );
        }
    }
}
