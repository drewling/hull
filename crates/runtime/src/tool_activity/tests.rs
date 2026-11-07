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
