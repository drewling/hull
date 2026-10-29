use hull_core::{AttemptId, RunId, ToolCallId};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, Weak},
};
use tokio::sync::watch;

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
        state.snapshot.active_call_count = 0;
        state.snapshot.phase = ToolActivityPhase::Finished;
        publish(&self.sender, &mut state.snapshot);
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

/// A pre-submit watch subscription. Dropping it unregisters the pending observer.
pub struct ToolActivitySubscription {
    run: RunId,
    session: Weak<ActivitySession>,
    receiver: watch::Receiver<ToolActivitySnapshot>,
    registry: Weak<ToolActivityRegistry>,
}

impl ToolActivitySubscription {
    #[must_use]
    pub fn receiver_mut(&mut self) -> &mut watch::Receiver<ToolActivitySnapshot> {
        &mut self.receiver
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
        Some(ToolActivitySubscription {
            run,
            session: Arc::downgrade(&session),
            receiver,
            registry: Arc::downgrade(self),
        })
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
    use super::{ToolActivityPhase, ToolActivityRegistry};
    use hull_core::{AttemptId, RunId, ToolCallId};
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
}
