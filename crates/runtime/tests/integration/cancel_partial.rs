use hull_core::{ContentBlock, Message, MessageId, Role, RunId, RunState, SeatId};
use hull_providers::{ProviderId, Route, RouteId};
use hull_runtime::{
    DeliverSeatMessageInput, ProviderRegistration, Runtime, SeatMessageExecution, ShutdownMode,
    testing::{ScriptedProvider, text_turn},
};
use hull_store::Store;
use std::{sync::Arc, time::Duration};
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

async fn runtime(root: &std::path::Path, started: Arc<Notify>) -> (Runtime, Arc<ScriptedProvider>) {
    runtime_with_gate(root, started, Arc::new(Notify::new())).await
}

async fn runtime_with_gate(
    root: &std::path::Path,
    started: Arc<Notify>,
    release: Arc<Notify>,
) -> (Runtime, Arc<ScriptedProvider>) {
    let provider = Arc::new(
        ScriptedProvider::new((0..3).map(|_| text_turn("partial answer")).collect())
            .with_gate(started, release),
    );
    let route = Route::new(
        RouteId::from("primary"),
        ProviderId::from("primary"),
        "https://example.invalid",
        "scripted",
        None,
    );
    let runtime = Runtime::open_with_providers(
        root,
        vec![route],
        vec![ProviderRegistration {
            id: ProviderId::from("primary"),
            name: "primary".into(),
            adapter: provider.clone(),
        }],
    )
    .await
    .unwrap();
    (runtime, provider)
}

fn message(seat: SeatId, run: RunId) -> DeliverSeatMessageInput {
    message_text(seat, run, "Hello")
}

fn message_text(seat: SeatId, run: RunId, text: &str) -> DeliverSeatMessageInput {
    DeliverSeatMessageInput {
        seat,
        message: Message::new(
            MessageId::new(),
            Role::User,
            vec![ContentBlock::Text { text: text.into() }],
        ),
        execution: SeatMessageExecution {
            run,
            work: None,
            route: RouteId::from("primary"),
            max_output_tokens: None,
        },
    }
}
#[tokio::test]
async fn cancelled_turn_exposes_partial_text_before_cancel_returns() {
    let root = tempfile::tempdir().unwrap();
    let started = Arc::new(Notify::new());
    let (runtime, provider) = runtime(root.path(), started.clone()).await;
    let first = RunId::new();
    let running = runtime.clone();
    let generation = tokio::spawn(async move {
        running
            .send_to_seat_with_cancellation(
                message(running.hull_seat_id(), first),
                tokio_util::sync::CancellationToken::new(),
            )
            .await?
            .wait_for_completion()
            .await
    });
    tokio::time::timeout(std::time::Duration::from_secs(10), started.notified())
        .await
        .unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(10), runtime.cancel(first))
        .await
        .expect("cancellation must finish after finalization")
        .unwrap();
    let transcript = runtime
        .transcript_page(None, first, None, 100, 65536)
        .await
        .unwrap();
    assert!(transcript.blocks.iter().any(|block| block.message.role() == Role::Assistant && block.message.content().iter().any(|content| matches!(content, ContentBlock::Text { text } if text == "partial answer"))));
    assert_eq!(
        runtime
            .run_record(None, first)
            .await
            .unwrap()
            .unwrap()
            .state,
        RunState::Cancelled
    );
    assert!(generation.await.unwrap().is_err());
    assert_eq!(provider.request_count(), 1);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn cancellation_during_store_admission_prevents_provider_dispatch() {
    let root = tempfile::tempdir().unwrap();
    let started = Arc::new(Notify::new());
    let (runtime, provider) = runtime(root.path(), started).await;
    let connection = rusqlite::Connection::open(root.path().join("hull.sqlite")).unwrap();
    connection.execute_batch("BEGIN IMMEDIATE").unwrap();
    let run = RunId::new();
    let activity = runtime.prepare_tool_activity(run).unwrap();
    let cancellation = CancellationToken::new();
    let delivery = runtime
        .send_to_seat_with_cancellation(message(runtime.hull_seat_id(), run), cancellation.clone())
        .await
        .unwrap();
    cancellation.cancel();
    connection.execute_batch("COMMIT").unwrap();
    assert!(delivery.wait_for_completion().await.is_err());
    assert_eq!(provider.request_count(), 0);
    assert_eq!(
        activity.snapshot().phase,
        hull_runtime::ToolActivityPhase::Finished
    );
    // The external writer may be released just before or after Store commits admission.
    let state = runtime
        .run_record(None, run)
        .await
        .unwrap()
        .map(|record| record.state);
    assert!(
        matches!(state, None | Some(RunState::Cancelled)),
        "cancellation may stop before Store creates a run, or persist a terminal cancellation; got {state:?}"
    );
    let current = runtime
        .active_seat_run(None, runtime.hull_seat_id())
        .await
        .unwrap();
    assert!(current.is_none(), "cancellation must not leave a live run");
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn cancellation_token_stops_an_admitted_seat_message() {
    let root = tempfile::tempdir().unwrap();
    let provider_started = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let (runtime, provider) =
        runtime_with_gate(root.path(), provider_started.clone(), release).await;
    let run = RunId::new();
    let mut activity = runtime.prepare_tool_activity(run).unwrap();
    let cancellation = CancellationToken::new();
    let delivery = runtime
        .send_to_seat_with_cancellation(message(runtime.hull_seat_id(), run), cancellation.clone())
        .await
        .unwrap();
    let (started, completion) = (delivery.admitted, delivery.completion);
    let admitted = tokio::time::timeout(std::time::Duration::from_secs(10), started)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(admitted.run, run);
    tokio::time::timeout(
        std::time::Duration::from_secs(10),
        provider_started.notified(),
    )
    .await
    .unwrap();

    let observer = tokio::spawn({
        let runtime = runtime.clone();
        let changed = activity.receiver_mut().clone();
        async move { runtime.wait_for_observed_run(admitted, changed).await }
    });
    cancellation.cancel();
    let completion = tokio::time::timeout(std::time::Duration::from_secs(10), completion)
        .await
        .unwrap()
        .unwrap();
    assert!(completion.is_err());
    assert_eq!(
        tokio::time::timeout(std::time::Duration::from_secs(10), observer)
            .await
            .unwrap()
            .unwrap()
            .unwrap(),
        RunState::Cancelled
    );
    assert_eq!(
        runtime.run_record(None, run).await.unwrap().unwrap().state,
        RunState::Cancelled
    );
    assert_eq!(provider.request_count(), 1);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn cancellation_token_removes_a_queued_seat_message_before_admission() {
    let root = tempfile::tempdir().unwrap();
    let provider_started = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let (runtime, provider) =
        runtime_with_gate(root.path(), provider_started.clone(), release.clone()).await;
    let first = RunId::new();
    let first_delivery = runtime
        .send_to_seat_with_cancellation(
            message(runtime.hull_seat_id(), first),
            tokio_util::sync::CancellationToken::new(),
        )
        .await
        .unwrap();
    tokio::time::timeout(
        std::time::Duration::from_secs(10),
        provider_started.notified(),
    )
    .await
    .unwrap();

    let queued_run = RunId::new();
    let cancellation = CancellationToken::new();
    let queued = runtime
        .send_to_seat_with_cancellation(
            message(runtime.hull_seat_id(), queued_run),
            cancellation.clone(),
        )
        .await
        .unwrap();
    let (started, completion) = (queued.admitted, queued.completion);
    cancellation.cancel();
    assert!(matches!(
        tokio::time::timeout(std::time::Duration::from_secs(10), started)
            .await
            .unwrap()
            .unwrap(),
        Err(hull_runtime::RuntimeError::RunNotActive)
    ));
    assert!(matches!(
        tokio::time::timeout(std::time::Duration::from_secs(10), completion)
            .await
            .unwrap()
            .unwrap(),
        Err(hull_runtime::RuntimeError::RunNotActive)
    ));
    assert!(
        runtime
            .run_record(None, queued_run)
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(provider.request_count(), 1);

    release.notify_one();
    first_delivery.wait_for_completion().await.unwrap();
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn a_taken_back_message_never_reaches_the_seat_and_the_others_run_in_order() {
    let root = tempfile::tempdir().unwrap();
    let provider_started = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let (runtime, provider) =
        runtime_with_gate(root.path(), provider_started.clone(), release.clone()).await;
    let seat = runtime.hull_seat_id();
    let send = |text: &str| {
        let input = message_text(seat, RunId::new(), text);
        let run = input.execution.run;
        let runtime = runtime.clone();
        async move {
            let handle = runtime
                .send_to_seat_with_cancellation(input, CancellationToken::new())
                .await
                .unwrap();
            (run, handle)
        }
    };
    let (_, first) = send("first").await;
    tokio::time::timeout(Duration::from_secs(10), provider_started.notified())
        .await
        .unwrap();
    let (wrong, wrong_handle) = send("use the wrong database").await;
    let (_, last) = send("also run the tests").await;
    assert!(wrong_handle.queued && last.queued && !first.queued);

    let waiting = runtime.queued_seat_messages(None, seat).unwrap();
    assert_eq!(waiting.len(), 2);
    assert_eq!(waiting[0].run, wrong);
    let taken = runtime
        .take_back_seat_message(wrong)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(taken, waiting[0].message);
    assert_eq!(runtime.queued_seat_messages(None, seat).unwrap().len(), 1);
    assert!(
        runtime
            .take_back_seat_message(wrong)
            .await
            .unwrap()
            .is_none()
    );
    assert!(matches!(
        wrong_handle.admitted.await.unwrap(),
        Err(hull_runtime::RuntimeError::RunNotActive)
    ));

    release.notify_one();
    first.wait_for_completion().await.unwrap();
    release.notify_one();
    last.wait_for_completion().await.unwrap();
    assert!(runtime.run_record(None, wrong).await.unwrap().is_none());
    let sent = provider.requests(|requests| {
        requests
            .iter()
            .map(|request| format!("{:?}", request.messages))
            .collect::<Vec<_>>()
    });
    assert_eq!(sent.len(), 2);
    assert!(sent[1].contains("also run the tests") && !sent.concat().contains("wrong database"));
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn a_message_the_seat_already_claimed_cannot_be_taken_back() {
    let root = tempfile::tempdir().unwrap();
    let provider_started = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let (runtime, provider) =
        runtime_with_gate(root.path(), provider_started.clone(), release.clone()).await;
    let seat = runtime.hull_seat_id();
    let first = runtime
        .send_to_seat_with_cancellation(
            message_text(seat, RunId::new(), "first"),
            CancellationToken::new(),
        )
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(10), provider_started.notified())
        .await
        .unwrap();
    let queued_run = RunId::new();
    let queued = runtime
        .send_to_seat_with_cancellation(
            message_text(seat, queued_run, "second"),
            CancellationToken::new(),
        )
        .await
        .unwrap();
    assert!(queued.queued);

    release.notify_one();
    first.wait_for_completion().await.unwrap();
    // The seat reading the message and taking it back race; once admitted, the seat has it.
    tokio::time::timeout(Duration::from_secs(10), queued.admitted)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert!(
        runtime
            .take_back_seat_message(queued_run)
            .await
            .unwrap()
            .is_none()
    );
    release.notify_one();
    tokio::time::timeout(Duration::from_secs(10), queued.completion)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(provider.request_count(), 2);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn shutdown_drains_turn_after_caller_drops() {
    let root = tempfile::tempdir().unwrap();
    let started = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let (runtime, provider) =
        runtime_with_gate(root.path(), started.clone(), release.clone()).await;
    let run = RunId::new();
    let running = runtime.clone();
    let delivery = tokio::spawn(async move {
        running
            .send_to_seat_with_cancellation(
                message(running.hull_seat_id(), run),
                tokio_util::sync::CancellationToken::new(),
            )
            .await
    })
    .await
    .unwrap()
    .unwrap();
    let waiter = tokio::spawn(delivery.wait_for_completion());
    tokio::time::timeout(std::time::Duration::from_secs(10), started.notified())
        .await
        .unwrap();
    waiter.abort();
    assert!(matches!(waiter.await, Err(error) if error.is_cancelled()));
    let shutdown = runtime.shutdown(ShutdownMode::Drain);
    tokio::pin!(shutdown);
    assert!(futures_util::poll!(shutdown.as_mut()).is_pending());
    release.notify_one();
    tokio::time::timeout(std::time::Duration::from_secs(10), shutdown)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(provider.request_count(), 1);
    let reopened = Store::open(root.path().join("hull.sqlite")).unwrap();
    assert_eq!(
        reopened.run_record(None, run).unwrap().unwrap().state,
        RunState::Completed
    );
}
#[expect(
    clippy::too_many_lines,
    reason = "The integration case keeps admission, first output, and completion ordering observable together."
)]
#[tokio::test]
async fn submitted_message_receipt_precedes_completion_and_keeps_its_first_delta() {
    let root = tempfile::tempdir().unwrap();
    let started_provider = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let (runtime, provider) =
        runtime_with_gate(root.path(), started_provider.clone(), release.clone()).await;
    let mut admitted = hull_runtime::testing::run_starts(&runtime);
    let run = RunId::new();

    let mut handle = runtime
        .send_to_seat_with_cancellation(
            message(runtime.hull_seat_id(), run),
            tokio_util::sync::CancellationToken::new(),
        )
        .await
        .unwrap();
    let started = handle.admitted;
    let mut completion = handle.completion;
    let receipt = tokio::time::timeout(std::time::Duration::from_secs(10), started)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(receipt.run, run);
    assert_eq!(
        runtime
            .active_seat_run(None, runtime.hull_seat_id())
            .await
            .unwrap(),
        Some(receipt)
    );
    assert_eq!(
        tokio::time::timeout(std::time::Duration::from_secs(10), admitted.recv())
            .await
            .unwrap()
            .unwrap(),
        hull_runtime::RunChange {
            project: receipt.project,
            owner: receipt.owner,
            run: receipt.run,
            state: Some(hull_core::RunState::Running),
        }
    );
    tokio::time::timeout(
        std::time::Duration::from_secs(10),
        started_provider.notified(),
    )
    .await
    .unwrap();
    let context_reset =
        tokio::time::timeout(std::time::Duration::from_secs(10), handle.deltas.recv())
            .await
            .unwrap()
            .unwrap();
    assert_eq!(context_reset.run, run);
    assert_eq!(
        context_reset.context_usage,
        Some(hull_runtime::ContextUsageState::Unknown)
    );
    let delta = tokio::time::timeout(std::time::Duration::from_secs(10), async {
        loop {
            let delta = handle.deltas.recv().await.unwrap();
            if !delta.text.is_empty() {
                break delta;
            }
        }
    })
    .await
    .unwrap();
    assert_eq!(delta.run, run);
    assert_eq!(delta.text, "partial answer");
    assert!(matches!(
        completion.try_recv(),
        Err(tokio::sync::oneshot::error::TryRecvError::Empty)
    ));

    release.notify_one();
    completion.await.unwrap().unwrap();
    assert!(
        runtime
            .active_seat_run(None, runtime.hull_seat_id())
            .await
            .unwrap()
            .is_none()
    );
    let context_completion =
        tokio::time::timeout(std::time::Duration::from_secs(10), handle.deltas.recv())
            .await
            .unwrap()
            .unwrap();
    assert_eq!(context_completion.run, run);
    assert_eq!(
        context_completion.context_usage,
        Some(hull_runtime::ContextUsageState::Unknown)
    );
    assert_eq!(handle.deltas.recv().await, None);
    assert_eq!(provider.request_count(), 1);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
fn portable_project(root: &std::path::Path) -> (hull_core::ProjectId, SeatId, std::path::PathBuf) {
    let project_root = root.join("project");
    std::fs::create_dir_all(project_root.join(".hull")).unwrap();
    std::fs::write(project_root.join("lead.md"), "Portable lead instructions").unwrap();
    let project = hull_core::ProjectId::new();
    let lead = SeatId::new();
    std::fs::write(
        project_root.join(".hull/project.json"),
        format!(r#"{{"version":1,"project":{{"id":"{project}","name":"Portable"}},"project_lead_seat_id":"{lead}","seats":[{{"id":"{lead}","name":"Lead","role":"lead","instructions":"lead.md"}}]}}"#),
    ).unwrap();
    (project, lead, project_root)
}

#[tokio::test]
async fn cancellation_reports_terminal_persistence_failure() {
    let root = tempfile::tempdir().unwrap();
    let started = Arc::new(Notify::new());
    let (runtime, provider) = runtime(root.path(), started.clone()).await;
    let run = RunId::new();
    let running = runtime.clone();
    let generation = tokio::spawn(async move {
        running
            .send_to_seat_with_cancellation(
                message(running.hull_seat_id(), run),
                tokio_util::sync::CancellationToken::new(),
            )
            .await?
            .wait_for_completion()
            .await
    });
    tokio::time::timeout(std::time::Duration::from_secs(10), started.notified())
        .await
        .unwrap();
    let connection = rusqlite::Connection::open(root.path().join("hull.sqlite")).unwrap();
    connection.execute_batch("CREATE TRIGGER reject_cancel BEFORE UPDATE OF state ON runs WHEN NEW.state='cancelled' BEGIN SELECT RAISE(ABORT, 'injected terminal failure'); END;").unwrap();
    assert!(runtime.cancel(run).await.is_err());
    assert!(generation.await.unwrap().is_err());
    assert_eq!(
        runtime.run_record(None, run).await.unwrap().unwrap().state,
        RunState::Running
    );
    assert_eq!(provider.request_count(), 1);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn shutdown_reports_failure_to_persist_cancelled_run() {
    let root = tempfile::tempdir().unwrap();
    let started = Arc::new(Notify::new());
    let (runtime, provider) = runtime(root.path(), started.clone()).await;
    let run = RunId::new();
    let running = runtime.clone();
    let generation = tokio::spawn(async move {
        running
            .send_to_seat_with_cancellation(
                message(running.hull_seat_id(), run),
                tokio_util::sync::CancellationToken::new(),
            )
            .await?
            .wait_for_completion()
            .await
    });
    tokio::time::timeout(std::time::Duration::from_secs(10), started.notified())
        .await
        .unwrap();
    let connection = rusqlite::Connection::open(root.path().join("hull.sqlite")).unwrap();
    connection.execute_batch("CREATE TRIGGER reject_shutdown_cancel BEFORE UPDATE OF state ON runs WHEN NEW.state='cancelled' BEGIN SELECT RAISE(ABORT, 'injected terminal failure'); END;").unwrap();
    assert!(runtime.shutdown(ShutdownMode::CancelActive).await.is_err());
    assert!(generation.await.unwrap().is_err());
    assert_eq!(provider.request_count(), 1);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test(flavor = "current_thread")]
async fn cancel_active_shutdown_catches_a_run_registered_after_its_initial_snapshot()
-> Result<(), Box<dyn std::error::Error>> {
    let root = tempfile::tempdir().unwrap();
    let (project, lead, project_root) = portable_project(root.path());
    let started = Arc::new(Notify::new());
    let (runtime, provider) =
        runtime_with_gate(root.path(), started.clone(), Arc::new(Notify::new())).await;
    runtime
        .import_project_folder(project_root)
        .await
        .unwrap()
        .unwrap();
    let task = hull_core::TaskId::new();
    runtime
        .create_task(project, task, "Work".into(), lead)
        .await
        .unwrap();
    runtime
        .request_seat_model_change(
            project,
            lead,
            hull_runtime::SeatModelRoute::new("primary").unwrap(),
        )
        .await
        .unwrap();
    let run = RunId::new();
    let prompt = Message::new(
        MessageId::new(),
        Role::User,
        vec![ContentBlock::Text { text: "Go".into() }],
    );
    let work = (hull_core::Scope::of_project(project), task);
    let delivery = runtime
        .generate_prepared_work_with_stream(run, work, lead, vec![prompt])
        .unwrap();
    let admitted = delivery.admitted;
    let completion = delivery.completion;
    let _handle = delivery.handle;
    let shutdown = runtime.shutdown(ShutdownMode::CancelActive);
    tokio::pin!(shutdown);
    // Current-thread scheduling leaves the prepared operation unpolled through this first snapshot.
    assert!(futures_util::poll!(shutdown.as_mut()).is_pending());
    let admission = tokio::time::timeout(Duration::from_secs(10), admitted).await??;
    assert_eq!(admission.run, run);
    tokio::time::timeout(Duration::from_secs(10), started.notified()).await?;
    assert!(futures_util::poll!(shutdown.as_mut()).is_pending());
    let joined = async move { tokio::join!(shutdown.as_mut(), completion) };
    let (shutdown_result, completion_result) =
        tokio::time::timeout(Duration::from_secs(10), joined).await?;
    shutdown_result?;
    assert!(completion_result.unwrap().is_err());
    assert_eq!(provider.request_count(), 1);
    let store = Store::open(root.path().join("hull.sqlite")).unwrap();
    let state = store.run_record(Some(project), run).unwrap().unwrap().state;
    assert_eq!(state, RunState::Cancelled);
    Ok(())
}

#[tokio::test]
async fn cancelled_partial_write_failure_reaches_generation_caller() {
    let root = tempfile::tempdir().unwrap();
    let started = Arc::new(Notify::new());
    let (runtime, _) = runtime(root.path(), started.clone()).await;
    let run = RunId::new();
    let running = runtime.clone();
    let generation = tokio::spawn(async move {
        running
            .send_to_seat_with_cancellation(
                message(running.hull_seat_id(), run),
                tokio_util::sync::CancellationToken::new(),
            )
            .await?
            .wait_for_completion()
            .await
    });
    tokio::time::timeout(std::time::Duration::from_secs(10), started.notified())
        .await
        .unwrap();
    let connection = rusqlite::Connection::open(root.path().join("hull.sqlite")).unwrap();
    connection.execute_batch("CREATE TRIGGER reject_partial BEFORE INSERT ON transcripts BEGIN SELECT RAISE(ABORT, 'injected transcript failure'); END;").unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(10), runtime.cancel(run))
        .await
        .expect("cancellation must not hang when transcript storage fails")
        .unwrap();
    let error = generation
        .await
        .unwrap()
        .expect_err("the failed transcript must be reported");
    assert!(!matches!(
        error,
        hull_runtime::RuntimeError::Provider(hull_providers::ProviderError::Cancelled)
    ));
    assert_eq!(
        runtime.run_record(None, run).await.unwrap().unwrap().state,
        RunState::Cancelled
    );
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
