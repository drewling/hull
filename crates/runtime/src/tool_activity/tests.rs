use super::{
    ToolActivityPhase, ToolActivityRegistry, ToolCallActivityStage,
    call_events::TOOL_CALL_EVENT_CAPACITY,
};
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
    assert_eq!(subscription.snapshot().active_call_count, 2);
    drop(first);
    assert_eq!(subscription.snapshot().active_call_count, 1);
    drop(second);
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
