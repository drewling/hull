use hull_core::{AttemptId, EffectId, RunId, ToolCallId};
use std::sync::Mutex;
use tokio::sync::broadcast;

pub(super) const TOOL_CALL_EVENT_CAPACITY: usize = 128;

/// Lifecycle boundary for one provider-proposed tool call.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ToolCallActivityStage {
    /// The complete assistant tool call was persisted, but dispatch was not yet admitted.
    Proposed,
    /// Store admitted dispatch under the current owner fence. This does not prove remote execution.
    DispatchAdmitted,
    /// Store admission was attempted but its result was ambiguous. This does not prove dispatch.
    AdmissionUncertain,
    /// A durable result was recorded after matching Store dispatch admission and settlement.
    Settled(ToolCallActivityOutcome),
    /// A durable result was recorded for a call that never reached dispatch admission.
    NotDispatched(ToolCallActivityOutcome),
    /// Admission or an admitted dispatch has no confirmed durable result and needs reconciliation.
    ReconcileRequired,
}

/// Redacted outcome category for a durably settled tool result.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ToolCallActivityOutcome {
    Success,
    Error,
    Denied,
    Unknown,
    Cancelled,
}

/// Bounded live lifecycle event for one tool call.
///
/// These events are not durable history and contain no arguments or results. Consumers must
/// reconcile from durable history after lag, closure, restart, or a missing terminal event. A
/// `Settled` event reports a stored outcome, not proof that a remote backend executed successfully.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ToolCallActivityEvent {
    pub run: RunId,
    pub attempt: AttemptId,
    /// Monotonic within the observed run generation. Gaps require durable reconciliation.
    pub sequence: u64,
    pub call: ToolCallId,
    pub effect: Option<EffectId>,
    pub stage: ToolCallActivityStage,
}

struct FeedState {
    tracked_effects: std::collections::HashMap<ToolCallId, EffectId>,
    sequence: u64,
}

/// Bounded, redacted events for one observed run. It does not persist lifecycle history.
pub(super) struct CallEventFeed {
    run: RunId,
    sender: broadcast::Sender<ToolCallActivityEvent>,
    state: Mutex<FeedState>,
}

impl CallEventFeed {
    pub(super) fn new(run: RunId) -> Self {
        let (sender, _) = broadcast::channel(TOOL_CALL_EVENT_CAPACITY);
        Self {
            run,
            sender,
            state: Mutex::new(FeedState {
                tracked_effects: std::collections::HashMap::new(),
                sequence: 0,
            }),
        }
    }

    pub(super) fn subscribe(&self) -> broadcast::Receiver<ToolCallActivityEvent> {
        self.sender.subscribe()
    }

    pub(super) fn clear(&self) {
        let mut state = lock_state(&self.state);
        state.tracked_effects.clear();
    }

    pub(super) fn publish(
        &self,
        attempt: AttemptId,
        call: ToolCallId,
        mut effect: Option<EffectId>,
        stage: ToolCallActivityStage,
    ) {
        let mut feed_state = lock_state(&self.state);
        let stage = match stage {
            ToolCallActivityStage::Proposed => {
                effect = None;
                ToolCallActivityStage::Proposed
            }
            ToolCallActivityStage::DispatchAdmitted => {
                if let Some(effect) = effect {
                    feed_state.tracked_effects.insert(call, effect);
                }
                ToolCallActivityStage::DispatchAdmitted
            }
            ToolCallActivityStage::AdmissionUncertain => {
                if let Some(effect) = effect {
                    feed_state.tracked_effects.insert(call, effect);
                }
                ToolCallActivityStage::AdmissionUncertain
            }
            ToolCallActivityStage::Settled(outcome) => {
                match feed_state.tracked_effects.remove(&call) {
                    Some(admitted_effect) if effect == Some(admitted_effect) => {
                        ToolCallActivityStage::Settled(outcome)
                    }
                    Some(admitted_effect) => {
                        effect = Some(admitted_effect);
                        ToolCallActivityStage::ReconcileRequired
                    }
                    None => {
                        effect = None;
                        ToolCallActivityStage::NotDispatched(outcome)
                    }
                }
            }
            ToolCallActivityStage::NotDispatched(outcome) => {
                if let Some(tracked_effect) = feed_state.tracked_effects.remove(&call) {
                    effect = Some(tracked_effect);
                    ToolCallActivityStage::ReconcileRequired
                } else {
                    effect = None;
                    ToolCallActivityStage::NotDispatched(outcome)
                }
            }
            ToolCallActivityStage::ReconcileRequired => ToolCallActivityStage::ReconcileRequired,
        };
        publish(
            &self.sender,
            &mut feed_state,
            ToolCallActivityEvent {
                run: self.run,
                attempt,
                sequence: 0,
                call,
                effect,
                stage,
            },
        );
    }

    pub(super) fn publish_reconcile_required(&self, attempt: AttemptId, call: ToolCallId) {
        let mut state = lock_state(&self.state);
        let Some(effect) = state.tracked_effects.remove(&call) else {
            return;
        };
        publish(
            &self.sender,
            &mut state,
            ToolCallActivityEvent {
                run: self.run,
                attempt,
                sequence: 0,
                call,
                effect: Some(effect),
                stage: ToolCallActivityStage::ReconcileRequired,
            },
        );
    }
}

fn lock_state(state: &Mutex<FeedState>) -> std::sync::MutexGuard<'_, FeedState> {
    state
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn publish(
    sender: &broadcast::Sender<ToolCallActivityEvent>,
    state: &mut FeedState,
    mut event: ToolCallActivityEvent,
) {
    state.sequence = state.sequence.saturating_add(1);
    event.sequence = state.sequence;
    // No receivers is normal when the UI is not observing this run.
    let _ = sender.send(event);
}
