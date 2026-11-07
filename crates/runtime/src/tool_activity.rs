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
mod tests;
