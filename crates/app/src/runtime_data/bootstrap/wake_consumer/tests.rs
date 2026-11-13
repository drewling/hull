use super::*;
use hull_core::{
    Actor, AnswerOrigin, ContentBlock, DecisionAnswer, DecisionResponsePayload, DecisionValue,
    Message, MessageId, Role, RunId, SeatId,
};
use hull_runtime::{
    AnswerDecisionInput, DecisionInboxFilter, DecisionReadContext, DeliverSeatMessageInput,
    ProviderError, RouteId, SeatMessageExecution,
    testing::{ScriptedProvider, tool_calls_turn},
};
use std::sync::Arc;

async fn answered_host_wake(runtime: &Runtime) -> hull_runtime::WakeIntent {
    runtime
        .send_to_seat(DeliverSeatMessageInput {
            command_id: CommandId::new(),
            seat: SeatId::HULL_LEAD,
            message: Message::new(
                MessageId::new(),
                Role::User,
                vec![ContentBlock::Text {
                    text: "Ask me".into(),
                }],
            ),
            execution: SeatMessageExecution {
                run: RunId::new(),
                work: None,
                route: RouteId::from("host-wake-test"),
                max_output_tokens: None,
            },
        })
        .await
        .unwrap();
    let context = DecisionReadContext::for_local_user_including_host(vec![]);
    let page = runtime
        .decision_inbox_page(&context, DecisionInboxFilter::WaitingOnYou, None, 10)
        .await
        .unwrap();
    let decision = &page.decisions[0];
    let option = &decision.request.response_options[0];
    runtime
        .answer_decision(AnswerDecisionInput {
            answer: DecisionAnswer {
                decision: decision.request.id,
                expected_revision: decision.request.revision,
                command: CommandId::new(),
                actor: Actor::User,
                origin: AnswerOrigin::Manual,
                selected_option: option.id,
                payload: DecisionResponsePayload::Choose {
                    value: DecisionValue::Text(option.label.clone()),
                },
                proposal: None,
                note: None,
            },
            owner: None,
            continuation_wake: Some(WakeId::new()),
        })
        .await
        .unwrap();
    runtime
        .pending_host_wakes_due_page(Timestamp::now(), None, 10)
        .await
        .unwrap()
        .wakes
        .remove(0)
}

fn scripted_question() -> hull_runtime::testing::Turn {
    tool_calls_turn(&[(
        "question",
        "project.ask_user",
        serde_json::json!({
            "question": "Continue?", "options": ["Yes", "No"]
        }),
    )])
}

#[tokio::test]
async fn pending_host_wake_is_reread_and_deferred_after_pre_admission_failure() {
    let root = tempfile::tempdir().unwrap();
    let provider = Arc::new(ScriptedProvider::new(vec![scripted_question()]));
    let runtime = super::super::test_support::scripted_host_runtime(root.path(), provider);
    let wake = answered_host_wake(&runtime).await;
    let error = RuntimeError::Provider(ProviderError::Transient);
    let mut stale = wake.clone();
    stale.revision = stale.revision.saturating_add(1);
    defer_host_dispatch_error(&runtime, &stale, &error).await;
    let still_due = runtime
        .pending_host_wakes_due_page(Timestamp::now(), None, 10)
        .await
        .unwrap();
    assert_eq!(still_due.wakes[0].revision, wake.revision);
    assert_eq!(still_due.wakes[0].attempts, 0);
    defer_host_dispatch_error(&runtime, &wake, &error).await;
    assert!(
        runtime
            .pending_host_wakes_due_page(Timestamp::now(), None, 10)
            .await
            .unwrap()
            .wakes
            .is_empty()
    );
    let later = Timestamp::from_utc(jiff::Timestamp::MAX).unwrap();
    let page = runtime
        .pending_host_wakes_due_page(later, None, 10)
        .await
        .unwrap();
    assert_eq!(page.wakes.len(), 1);
    let deferred = &page.wakes[0];
    assert_eq!(deferred.id, wake.id);
    assert_eq!(deferred.attempts, 1);
    assert!(deferred.revision > wake.revision);
    assert!(deferred.next_attempt_at.is_some());
    assert_eq!(deferred.last_failure, Some(WakeFailure::Transient));
}

#[tokio::test]
async fn post_admission_provider_failure_does_not_defer_or_redispatch_host_wake() {
    let root = tempfile::tempdir().unwrap();
    let provider = Arc::new(ScriptedProvider::new(vec![
        scripted_question(),
        vec![Err(ProviderError::Transient)],
    ]));
    let runtime = super::super::test_support::scripted_host_runtime(root.path(), provider.clone());
    let wake = answered_host_wake(&runtime).await;
    let mut admitted = runtime.subscribe_run_admitted();
    let (_stop, mut stop_rx) = oneshot::channel();
    let (outcome, _) = scan_due_wakes(
        &runtime,
        None,
        Some(RouteId::from("host-wake-test")),
        Timestamp::now(),
        &mut stop_rx,
    )
    .await
    .unwrap();
    assert!(matches!(outcome, ScanOutcome::Complete));
    let event = admitted.try_recv().expect("wake run was admitted");
    let run = runtime
        .run_record(None, event.run)
        .await
        .unwrap()
        .expect("admitted run persisted");
    assert_eq!(run.state, hull_core::RunState::Failed);
    assert_eq!(provider.request_count(), 2);
    let later = Timestamp::from_utc(jiff::Timestamp::MAX).unwrap();
    assert!(
        runtime
            .pending_host_wakes_due_page(later, None, 10)
            .await
            .unwrap()
            .wakes
            .is_empty()
    );
    defer_host_dispatch_error(
        &runtime,
        &wake,
        &RuntimeError::Provider(ProviderError::Transient),
    )
    .await;
    let (outcome, _) = scan_due_wakes(
        &runtime,
        None,
        Some(RouteId::from("host-wake-test")),
        later,
        &mut stop_rx,
    )
    .await
    .unwrap();
    assert!(matches!(outcome, ScanOutcome::Complete));
    assert_eq!(provider.request_count(), 2);
}
