use super::*;
use hull_core::{
    Actor, AnswerOrigin, ContentBlock, DecisionAnswer, DecisionResponsePayload, DecisionValue,
    Message, MessageId, Role, RunId, SeatId,
};
use hull_runtime::{
    AnswerDecisionInput, DecisionInboxFilter, DecisionReadContext, DeliverSeatMessageInput,
    ProviderError, RouteId, SeatMessageExecution, StoreError, WakeFailure,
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
        .unwrap()
        .wait_for_completion()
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
#[expect(
    clippy::too_many_lines,
    reason = "Exercise independent scans and graceful drain against real Runtime wakes."
)]
async fn held_host_continuation_does_not_block_project_wake_and_drains() {
    use hull_core::{
        ArtifactRef, ContentHash, CreateWorkInput, ProjectRelativePath, Scope, TaskId,
    };
    use hull_runtime::{HostProviderRouteSettings, WorkExecutionInputV1, testing::text_turn};
    use tokio::sync::Notify;
    let root = tempfile::tempdir().unwrap();
    let started = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let provider = Arc::new(
        ScriptedProvider::new(vec![scripted_question(), text_turn("continued")])
            .with_gate(started.clone(), release.clone()),
    );
    let runtime = super::super::test_support::scripted_host_runtime(root.path(), provider.clone());
    let settings = HostProviderRouteSettings {
        default_route: Some(RouteId::from("host-wake-test")),
        ..Default::default()
    };
    runtime
        .set_initial_host_provider_route_settings(settings.clone())
        .unwrap();
    let asking = runtime.clone();
    let ask = tokio::spawn(async move { answered_host_wake(&asking).await });
    tokio::time::timeout(Duration::from_secs(5), started.notified())
        .await
        .unwrap();
    release.notify_one();
    ask.await.unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    runtime
        .create_project(
            CommandId::new(),
            project,
            "Test".into(),
            root.path().to_owned(),
        )
        .await
        .unwrap();
    runtime
        .create_seat(
            CommandId::new(),
            project,
            seat,
            "Worker".into(),
            "worker".into(),
        )
        .await
        .unwrap();
    runtime
        .create_work(CreateWorkInput {
            command_id: CommandId::new(),
            task,
            scope: Scope::of_project(project),
            title: "Work".into(),
            outcome: "Done".into(),
            done_condition: "Done".into(),
            owner: seat,
            source_revision: None,
        })
        .await
        .unwrap();
    let bytes = serde_json::to_vec(&WorkExecutionInputV1 {
        version: 1,
        messages: vec![Message::new(
            MessageId::new(),
            Role::User,
            vec![ContentBlock::Text {
                text: "project work".into(),
            }],
        )],
    })
    .unwrap();
    let path = ProjectRelativePath::new(format!("{project}/work/input.json")).unwrap();
    let file = root.path().join("artifacts").join(path.as_str());
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(file, &bytes).unwrap();
    runtime
        .set_work_execution_input(
            project,
            task,
            Actor::User,
            0,
            ArtifactRef {
                path,
                content_hash: ContentHash::sha256(&bytes),
                media_type: Some("application/json".into()),
            },
        )
        .await
        .unwrap();
    let contexts = Arc::new(
        super::super::project_contexts::test_support::without_data_dir(
            Some(project),
            runtime.clone(),
            settings,
        ),
    );
    let (stop, stop_rx) = oneshot::channel();
    let mut admitted = runtime.subscribe_run_admitted();
    let consumer = tokio::spawn(run(
        contexts,
        runtime.clone(),
        Some(RouteId::from("host-wake-test")),
        stop_rx,
    ));
    tokio::time::timeout(Duration::from_secs(5), started.notified())
        .await
        .unwrap();
    let wake = WakeId::new();
    let sql = format!(
        "INSERT INTO wake_intents(id,project_id,task_id,target_seat,state) VALUES('{wake}','{project}','{task}','{seat}','pending')"
    );
    assert!(
        std::process::Command::new("sqlite3")
            .arg(root.path().join("hull.sqlite"))
            .arg(sql)
            .status()
            .unwrap()
            .success()
    );
    let project_run = tokio::time::timeout(Duration::from_secs(12), async {
        loop {
            let event = admitted.recv().await.unwrap();
            if event.project == Some(project) {
                break event.run;
            }
        }
    })
    .await
    .expect("project wake must be admitted while the host provider is held");
    tokio::time::timeout(Duration::from_secs(5), started.notified())
        .await
        .unwrap();
    assert_eq!(provider.request_count(), 3);
    stop.send(()).unwrap();
    assert!(!consumer.is_finished(), "shutdown must drain the held runs");
    release.notify_waiters();
    tokio::time::timeout(Duration::from_secs(5), consumer)
        .await
        .expect("consumer drains both scans")
        .unwrap();
    let record = runtime
        .run_record(Some(project), project_run)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(record.state, hull_core::RunState::Completed);
    assert_eq!(
        provider.request_count(),
        3,
        "shutdown must not replay either wake"
    );
    runtime
        .shutdown(hull_runtime::ShutdownMode::Drain)
        .await
        .unwrap();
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
    handle_dispatch_error(&runtime, None, &stale, &error).await;
    let still_due = runtime
        .pending_host_wakes_due_page(Timestamp::now(), None, 10)
        .await
        .unwrap();
    assert_eq!(still_due.wakes[0].revision, wake.revision);
    assert_eq!(still_due.wakes[0].attempts, 0);
    handle_dispatch_error(&runtime, None, &wake, &error).await;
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
    handle_dispatch_error(
        &runtime,
        None,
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

#[tokio::test]
async fn direct_host_wake_state_skips_deferral_but_wrapped_state_retries() {
    let root = tempfile::tempdir().unwrap();
    let runtime = super::super::test_support::scripted_host_runtime(
        root.path(),
        Arc::new(ScriptedProvider::new(vec![scripted_question()])),
    );
    let wake = answered_host_wake(&runtime).await;
    handle_dispatch_error(
        &runtime,
        None,
        &wake,
        &RuntimeError::Store(StoreError::WakeNotEligible),
    )
    .await;
    let pending = runtime
        .pending_host_wakes_due_page(Timestamp::now(), None, 10)
        .await
        .unwrap();
    assert_eq!(pending.wakes[0].attempts, 0);

    let wrapped = RuntimeError::Store(StoreError::caused(
        StoreError::WakeNotEligible,
        std::io::Error::other("wrapped wake error"),
    ));
    handle_dispatch_error(&runtime, None, &wake, &wrapped).await;
    let later = Timestamp::from_utc(jiff::Timestamp::MAX).unwrap();
    let deferred = runtime
        .pending_host_wakes_due_page(later, None, 10)
        .await
        .unwrap();
    assert_eq!(deferred.wakes[0].attempts, 1);
    runtime
        .shutdown(hull_runtime::ShutdownMode::Drain)
        .await
        .unwrap();
}

#[tokio::test]
async fn host_recovery_only_treats_direct_busy_and_ineligible_as_non_failures() {
    let cases: [(fn() -> StoreError, bool); 4] = [
        (|| StoreError::OwnerBusy, true),
        (|| StoreError::WakeNotEligible, true),
        (|| StoreError::WorkBlocked, false),
        (|| StoreError::ProjectArchived, false),
    ];
    for (make_error, leave_pending) in cases {
        for wrapped in [false, true] {
            let root = tempfile::tempdir().unwrap();
            let runtime = super::super::test_support::scripted_host_runtime(
                root.path(),
                Arc::new(ScriptedProvider::new(vec![scripted_question()])),
            );
            let wake = answered_host_wake(&runtime).await;
            let error = if wrapped {
                StoreError::caused(make_error(), std::io::Error::other("wrapped"))
            } else {
                make_error()
            };
            let outcome = runtime
                .recover_wake_dispatch_failure(
                    None,
                    &wake,
                    &RuntimeError::Store(error),
                    Timestamp::now(),
                )
                .await;
            if leave_pending && !wrapped {
                assert!(matches!(outcome, WakeRecoveryOutcome::LeavePending));
            } else {
                assert!(matches!(
                    outcome,
                    WakeRecoveryOutcome::Deferred(WakeRetryDecision::RetryAt(_))
                ));
            }
            let later = Timestamp::from_utc(jiff::Timestamp::MAX).unwrap();
            let pending = runtime
                .pending_host_wakes_due_page(later, None, 10)
                .await
                .unwrap();
            assert_eq!(pending.wakes.len(), 1);
            assert_eq!(
                pending.wakes[0].attempts,
                u32::from(!(leave_pending && !wrapped))
            );
            runtime
                .shutdown(hull_runtime::ShutdownMode::Drain)
                .await
                .unwrap();
        }
    }
}

#[tokio::test]
async fn direct_dispatch_blocker_skips_deferral_but_wrapped_blocker_retries() {
    let root = tempfile::tempdir().unwrap();
    let runtime = super::super::test_support::scripted_host_runtime(
        root.path(),
        Arc::new(ScriptedProvider::new(vec![scripted_question()])),
    );
    let wake = answered_host_wake(&runtime).await;
    let project = ProjectId::new();
    handle_dispatch_error(
        &runtime,
        Some(project),
        &wake,
        &RuntimeError::Store(StoreError::WorkBlocked),
    )
    .await;
    let pending = runtime
        .pending_host_wakes_due_page(Timestamp::now(), None, 10)
        .await
        .unwrap();
    assert_eq!(pending.wakes[0].attempts, 0);

    let wrapped = RuntimeError::Store(StoreError::caused(
        StoreError::WorkBlocked,
        std::io::Error::other("wrapped blocked work"),
    ));
    handle_dispatch_error(&runtime, Some(project), &wake, &wrapped).await;
    let later = Timestamp::from_utc(jiff::Timestamp::MAX).unwrap();
    let deferred = runtime
        .pending_host_wakes_due_page(later, None, 10)
        .await
        .unwrap();
    assert_eq!(deferred.wakes[0].attempts, 1);
    runtime
        .shutdown(hull_runtime::ShutdownMode::Drain)
        .await
        .unwrap();
}
