use super::run;
use hull_core::{
    Actor, AnswerOrigin, CommandId, ContentBlock, DecisionAnswer, DecisionResponsePayload,
    DecisionValue, Message, MessageId, ProjectId, Role, RunId, SeatId, Timestamp, WakeFailure,
    WakeId,
};
use hull_runtime::{
    AnswerDecisionInput, DecisionInboxFilter, DecisionReadContext, DeliverSeatMessageInput,
    ProjectRuntimeContexts, ProviderError, RouteId, Runtime, RuntimeError, SeatMessageExecution,
    StoreError,
    testing::{
        ScanOutcome, ScriptedProvider, defer_host_dispatch_error, handle_dispatch_error,
        scan_due_wakes, tool_calls_turn,
    },
};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::oneshot;

async fn answered_host_wake(runtime: &Runtime) -> hull_core::WakeIntent {
    runtime
        .send_to_seat_with_cancellation(
            DeliverSeatMessageInput {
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
            },
            tokio_util::sync::CancellationToken::new(),
        )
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
    let runtime =
        super::super::test_support::scripted_host_runtime(root.path(), provider.clone()).await;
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
        .create_project(project, "Test".into(), root.path().to_owned())
        .await
        .unwrap();
    runtime
        .create_seat(project, seat, "Worker".into(), "worker".into())
        .await
        .unwrap();
    runtime
        .create_work(CreateWorkInput {
            task,
            scope: Scope::of_project(project),
            title: "Work".into(),
            outcome: "Done".into(),
            done_condition: "Done".into(),
            owner: seat,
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
            0,
            ArtifactRef {
                path,
                content_hash: ContentHash::sha256(&bytes),
                media_type: Some("application/json".into()),
                integrity_commitment: None,
            },
        )
        .await
        .unwrap();
    let contexts = Arc::new(ProjectRuntimeContexts::new(
        None,
        Some(project),
        runtime.clone(),
        settings,
    ));
    let (stop, stop_rx) = oneshot::channel();
    let mut admitted = hull_runtime::testing::run_starts(&runtime);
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
async fn host_wake_failure_deferral_rejects_stale_and_repeated_attempts() {
    let root = tempfile::tempdir().unwrap();
    let provider = Arc::new(ScriptedProvider::new(vec![scripted_question()]));
    let runtime = super::super::test_support::scripted_host_runtime(root.path(), provider).await;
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
    let runtime =
        super::super::test_support::scripted_host_runtime(root.path(), provider.clone()).await;
    let wake = answered_host_wake(&runtime).await;
    let mut admitted = hull_runtime::testing::run_starts(&runtime);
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

#[tokio::test]
async fn direct_host_wake_state_skips_deferral_but_wrapped_state_retries() {
    let root = tempfile::tempdir().unwrap();
    let runtime = super::super::test_support::scripted_host_runtime(
        root.path(),
        Arc::new(ScriptedProvider::new(vec![scripted_question()])),
    )
    .await;
    let wake = answered_host_wake(&runtime).await;
    defer_host_dispatch_error(
        &runtime,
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
    defer_host_dispatch_error(&runtime, &wake, &wrapped).await;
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
async fn direct_dispatch_blocker_skips_deferral_but_wrapped_blocker_retries() {
    let root = tempfile::tempdir().unwrap();
    let runtime = super::super::test_support::scripted_host_runtime(
        root.path(),
        Arc::new(ScriptedProvider::new(vec![scripted_question()])),
    )
    .await;
    let wake = answered_host_wake(&runtime).await;
    let project = ProjectId::new();
    handle_dispatch_error(
        &runtime,
        project,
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
    handle_dispatch_error(&runtime, project, &wake, &wrapped).await;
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
