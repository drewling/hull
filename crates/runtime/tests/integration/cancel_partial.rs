use hull_core::{CommandId, ContentBlock, Message, MessageId, Role, RunId, RunState, SeatId};
use hull_providers::{ProviderId, Route, RouteId};
use hull_runtime::{
    DeliverSeatMessageInput, ProviderRegistration, Runtime, SeatMessageExecution, ShutdownMode,
    testing::{ScriptedProvider, text_turn},
};
use hull_store::Store;
use std::sync::Arc;
use tokio::sync::Notify;

fn runtime(root: &std::path::Path, started: Arc<Notify>) -> (Runtime, Arc<ScriptedProvider>) {
    let provider = Arc::new(
        ScriptedProvider::new(vec![text_turn("partial answer")])
            .with_gate(started, Arc::new(Notify::new())),
    );
    let route = Route::new(
        RouteId::from("primary"),
        ProviderId::from("primary"),
        "https://example.invalid",
        "scripted",
        None,
    );
    let runtime = Runtime::new(
        Store::open(root.join("store.sqlite")).unwrap(),
        root.join("artifacts"),
        vec![route],
        vec![ProviderRegistration {
            id: ProviderId::from("primary"),
            name: "primary".into(),
            adapter: provider.clone(),
        }],
    )
    .unwrap();
    (runtime, provider)
}

fn message(seat: SeatId, run: RunId) -> DeliverSeatMessageInput {
    DeliverSeatMessageInput {
        command_id: CommandId::new(),
        seat,
        message: Message::new(
            MessageId::new(),
            Role::User,
            vec![ContentBlock::Text {
                text: "Hello".into(),
            }],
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
    let (runtime, provider) = runtime(root.path(), started.clone());
    let first = RunId::new();
    let running = runtime.clone();
    let generation = tokio::spawn(async move {
        running
            .send_to_seat(message(running.hull_seat_id(), first))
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
        .transcript_content_page(None, first, None, 100, 65536)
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
async fn cancellation_before_store_admission_prevents_provider_dispatch() {
    let root = tempfile::tempdir().unwrap();
    let started = Arc::new(Notify::new());
    let (runtime, provider) = runtime(root.path(), started);
    let connection = rusqlite::Connection::open(root.path().join("store.sqlite")).unwrap();
    connection.execute_batch("BEGIN IMMEDIATE").unwrap();
    let run = RunId::new();
    let running = runtime.clone();
    let (sending, sent) = tokio::sync::oneshot::channel();
    let generation = tokio::spawn(async move {
        sending.send(()).unwrap();
        running
            .send_to_seat(message(running.hull_seat_id(), run))
            .await
    });
    sent.await.unwrap();
    let cancelling = runtime.clone();
    let (cancelling_started, cancellation_started) = tokio::sync::oneshot::channel();
    let cancellation = tokio::spawn(async move {
        cancelling_started.send(()).unwrap();
        cancelling.cancel(run).await
    });
    cancellation_started.await.unwrap();
    connection.execute_batch("COMMIT").unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(10), cancellation)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert!(generation.await.unwrap().is_err());
    assert_eq!(provider.request_count(), 0);
    if let Some(record) = runtime.run_record(None, run).await.unwrap() {
        assert_eq!(record.state, RunState::Cancelled);
    }
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn dropping_send_waiter_does_not_drop_the_active_turn() {
    let root = tempfile::tempdir().unwrap();
    let started = Arc::new(Notify::new());
    let (runtime, provider) = runtime(root.path(), started.clone());
    let run = RunId::new();
    let running = runtime.clone();
    let waiter = tokio::spawn(async move {
        running
            .send_to_seat(message(running.hull_seat_id(), run))
            .await
    });
    tokio::time::timeout(std::time::Duration::from_secs(10), started.notified())
        .await
        .unwrap();
    waiter.abort();
    assert!(matches!(waiter.await, Err(error) if error.is_cancelled()));
    tokio::time::timeout(std::time::Duration::from_secs(10), runtime.cancel(run))
        .await
        .expect("cancellation must finish")
        .unwrap();
    assert_eq!(
        runtime.run_record(None, run).await.unwrap().unwrap().state,
        RunState::Cancelled
    );
    let transcript = runtime
        .transcript_content_page(None, run, None, 100, 65536)
        .await
        .unwrap();
    assert!(transcript.blocks.iter().any(|block| block.message.role() == Role::Assistant && block.message.content().iter().any(|content| matches!(content, ContentBlock::Text { text } if text == "partial answer"))));
    assert_eq!(provider.request_count(), 1);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn concurrent_cancellations_publish_terminal_after_partial_transcript() {
    let root = tempfile::tempdir().unwrap();
    let started = Arc::new(Notify::new());
    let (runtime, provider) = runtime(root.path(), started.clone());
    let mut changes = runtime.subscribe_changes();
    let run = RunId::new();
    let running = runtime.clone();
    let generation = tokio::spawn(async move {
        running
            .send_to_seat(message(running.hull_seat_id(), run))
            .await
    });
    tokio::time::timeout(std::time::Duration::from_secs(10), started.notified())
        .await
        .unwrap();
    let cancellations = async {
        let (first, second) = tokio::join!(runtime.cancel(run), runtime.cancel(run));
        first.unwrap();
        second.unwrap();
    };
    let terminal = async {
        loop {
            let hull_runtime::RuntimeChange::Run(change) = changes.recv().await.unwrap() else {
                continue;
            };
            if change.run == run && change.state == Some(RunState::Cancelled) {
                break;
            }
        }
        let transcript = runtime
            .transcript_content_page(None, run, None, 100, 65536)
            .await
            .unwrap();
        assert!(transcript.blocks.iter().any(|block| block.message.role() == Role::Assistant
            && block.message.content().iter().any(|content| matches!(content, ContentBlock::Text { text } if text == "partial answer"))));
    };
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        tokio::join!(cancellations, terminal)
    })
    .await
    .expect("both cancellation callers and the terminal hint must finish");
    assert!(generation.await.unwrap().is_err());
    assert_eq!(provider.request_count(), 1);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn cancellation_reports_terminal_persistence_failure() {
    let root = tempfile::tempdir().unwrap();
    let started = Arc::new(Notify::new());
    let (runtime, provider) = runtime(root.path(), started.clone());
    let run = RunId::new();
    let running = runtime.clone();
    let generation = tokio::spawn(async move {
        running
            .send_to_seat(message(running.hull_seat_id(), run))
            .await
    });
    tokio::time::timeout(std::time::Duration::from_secs(10), started.notified())
        .await
        .unwrap();
    let connection = rusqlite::Connection::open(root.path().join("store.sqlite")).unwrap();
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
    let (runtime, provider) = runtime(root.path(), started.clone());
    let run = RunId::new();
    let running = runtime.clone();
    let generation = tokio::spawn(async move {
        running
            .send_to_seat(message(running.hull_seat_id(), run))
            .await
    });
    tokio::time::timeout(std::time::Duration::from_secs(10), started.notified())
        .await
        .unwrap();
    let connection = rusqlite::Connection::open(root.path().join("store.sqlite")).unwrap();
    connection.execute_batch("CREATE TRIGGER reject_shutdown_cancel BEFORE UPDATE OF state ON runs WHEN NEW.state='cancelled' BEGIN SELECT RAISE(ABORT, 'injected terminal failure'); END;").unwrap();
    assert!(runtime.shutdown(ShutdownMode::CancelActive).await.is_err());
    assert!(generation.await.unwrap().is_err());
    assert_eq!(provider.request_count(), 1);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn cancelled_partial_write_failure_reaches_generation_caller() {
    let root = tempfile::tempdir().unwrap();
    let started = Arc::new(Notify::new());
    let (runtime, _) = runtime(root.path(), started.clone());
    let run = RunId::new();
    let running = runtime.clone();
    let generation = tokio::spawn(async move {
        running
            .send_to_seat(message(running.hull_seat_id(), run))
            .await
    });
    tokio::time::timeout(std::time::Duration::from_secs(10), started.notified())
        .await
        .unwrap();
    let connection = rusqlite::Connection::open(root.path().join("store.sqlite")).unwrap();
    connection.execute_batch("CREATE TRIGGER reject_partial BEFORE INSERT ON transcripts BEGIN SELECT RAISE(ABORT, 'injected transcript failure'); END;").unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(10), runtime.cancel(run))
        .await
        .expect("cancellation must not hang when transcript storage fails")
        .unwrap();
    let error = generation
        .await
        .unwrap()
        .err()
        .expect("the failed transcript must be reported");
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
