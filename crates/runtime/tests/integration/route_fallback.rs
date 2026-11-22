use hull_core::{
    CommandId, ContentBlock, Message, MessageId, ProjectId, Role, RunId, RunState, Scope, SeatId,
    TaskId,
};
use hull_providers::{ProviderError, ProviderEvent, ProviderId, Route, RouteId};
use hull_runtime::{
    DeliverSeatMessageInput, HostProviderRouteSettings, ProviderRegistration, Runtime,
    SeatMessageExecution, ShutdownMode,
    testing::{ScriptedProvider, Turn, text_turn, tool_turn},
};
use hull_store::Store;
use std::sync::Arc;

fn runtime(
    root: &std::path::Path,
    turns: Vec<Turn>,
    fallback_turns: Vec<Turn>,
) -> (Runtime, Arc<ScriptedProvider>, Arc<ScriptedProvider>) {
    let primary = Arc::new(ScriptedProvider::new(turns));
    let fallback = Arc::new(ScriptedProvider::new(fallback_turns));
    let providers = [("primary", primary.clone()), ("fallback", fallback.clone())];
    let routes = providers
        .iter()
        .map(|(name, _)| {
            Route::new(
                RouteId::from(*name),
                ProviderId::from(*name),
                "https://example.invalid",
                "scripted-model",
                None,
            )
        })
        .collect();
    let registrations = providers
        .into_iter()
        .map(|(name, adapter)| ProviderRegistration {
            id: ProviderId::from(name),
            name: name.into(),
            adapter,
        })
        .collect();
    let runtime = Runtime::new(
        Store::open(root.join("store.sqlite")).unwrap(),
        root.join("artifacts"),
        routes,
        registrations,
    )
    .unwrap();
    runtime
        .set_initial_host_provider_route_settings(HostProviderRouteSettings {
            default_route: Some(RouteId::from("primary")),
            configured_routes: vec![RouteId::from("primary"), RouteId::from("fallback")],
            ..HostProviderRouteSettings::default()
        })
        .unwrap();
    (runtime, primary, fallback)
}

fn message(run: RunId, seat: SeatId) -> DeliverSeatMessageInput {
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
async fn rate_limited_or_unavailable_route_completes_on_next_route_with_transcript_notice() {
    for error in [
        ProviderError::RateLimited { retry_after: None },
        ProviderError::Transient,
        ProviderError::MaxTokens {
            max_output_tokens: 1,
        },
    ] {
        let root = tempfile::tempdir().unwrap();
        let (runtime, primary, fallback) = runtime(
            root.path(),
            vec![vec![Err(error)]],
            vec![text_turn("Recovered")],
        );
        let run = RunId::new();
        runtime
            .send_to_seat_with_cancellation(
                message(run, runtime.hull_seat_id()),
                tokio_util::sync::CancellationToken::new(),
            )
            .await
            .unwrap()
            .wait_for_completion()
            .await
            .unwrap();
        let record = runtime.run_record(None, run).await.unwrap().unwrap();
        assert_eq!(record.state, RunState::Completed);
        assert_eq!(record.attempt.get(), 2);
        assert_eq!(record.route_id, "fallback");
        assert_eq!(primary.request_count(), 1);
        assert_eq!(fallback.request_count(), 1);
        let transcript = runtime
            .transcript_content_page(None, run, None, 100, 65536)
            .await
            .unwrap();
        let text = transcript
            .blocks
            .iter()
            .flat_map(|block| block.message.content())
            .filter_map(|block| match block {
                ContentBlock::Text { text } => Some(text.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n");
        assert!(text.contains("Hull couldn't get a response from scripted-model"));
        assert!(text.contains("Recovered"));
        assert_eq!(
            transcript
                .blocks
                .iter()
                .filter(|block| block.message.role() == Role::User)
                .count(),
            1
        );
        runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    }
}

#[tokio::test]
async fn project_task_fallback_preserves_task_lineage_and_records_notice() {
    let root = tempfile::tempdir().unwrap();
    let (runtime, primary, fallback) = runtime(
        root.path(),
        vec![vec![Err(ProviderError::Transient)]],
        vec![text_turn("Recovered")],
    );
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    runtime
        .create_project(project, "Project".into(), root.path().to_path_buf())
        .await
        .unwrap();
    runtime
        .create_seat(project, seat, "Worker".into(), "worker".into())
        .await
        .unwrap();
    runtime
        .create_task(project, task, "Work".into(), seat)
        .await
        .unwrap();
    let run = RunId::new();
    let mut input = message(run, runtime.hull_seat_id());
    input.seat = seat;
    input.execution.work = Some((Scope::new(project, None, None).unwrap(), task));
    runtime
        .send_to_seat_with_cancellation(input, tokio_util::sync::CancellationToken::new())
        .await
        .unwrap()
        .wait_for_completion()
        .await
        .unwrap();
    let record = runtime
        .run_record(Some(project), run)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(record.attempt.get(), 2);
    assert_eq!(record.route_id, "fallback");
    assert_eq!(record.state, RunState::Completed);
    assert_eq!((primary.request_count(), fallback.request_count()), (1, 1));
    let transcript = runtime
        .transcript_content_page(Some(project), run, None, 100, 65536)
        .await
        .unwrap();
    assert!(transcript.blocks.iter().flat_map(|block| block.message.content()).any(|content| matches!(content, ContentBlock::Text { text } if text.contains("Hull couldn't get a response from scripted-model"))));
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn fallback_never_replays_an_attempt_after_output_or_tool_activity() {
    let error = || Err(ProviderError::Transient);
    let mut partial_tool = tool_turn("pending", "list_projects", serde_json::json!({}));
    partial_tool.truncate(1);
    partial_tool.push(error());
    let scenarios = [
        vec![vec![
            Ok(ProviderEvent::TextDelta("partial".into())),
            error(),
        ]],
        vec![partial_tool],
        vec![
            tool_turn("dispatched", "list_projects", serde_json::json!({})),
            vec![error()],
        ],
    ];
    for turns in scenarios {
        let root = tempfile::tempdir().unwrap();
        let expected_calls = turns.len();
        let (runtime, primary, fallback) =
            runtime(root.path(), turns, vec![text_turn("Recovered")]);
        let run = RunId::new();
        let _result = runtime
            .send_to_seat_with_cancellation(
                message(run, runtime.hull_seat_id()),
                tokio_util::sync::CancellationToken::new(),
            )
            .await
            .unwrap()
            .wait_for_completion()
            .await;
        assert_eq!(primary.request_count(), expected_calls);
        assert_eq!(fallback.request_count(), 0);
        let record = runtime.run_record(None, run).await.unwrap().unwrap();
        assert_eq!(record.attempt.get(), 1);
        assert_ne!(record.state, RunState::Completed);
        if expected_calls == 2 {
            let transcript = runtime
                .transcript_content_page(None, run, None, 100, 65536)
                .await
                .unwrap();
            assert!(transcript.blocks.iter().flat_map(|block| block.message.content()).any(|block| matches!(
                block,
                ContentBlock::ToolResult(result) if matches!(result.outcome(), hull_core::ToolOutcome::Success { .. })
            )));
        }
        runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    }
}

#[tokio::test]
async fn authentication_and_cancellation_do_not_fall_back() {
    for error in [ProviderError::Authentication, ProviderError::Cancelled] {
        let root = tempfile::tempdir().unwrap();
        let (runtime, primary, fallback) = runtime(
            root.path(),
            vec![vec![Err(error)]],
            vec![text_turn("Recovered")],
        );
        let run = RunId::new();
        let _result = runtime
            .send_to_seat_with_cancellation(
                message(run, runtime.hull_seat_id()),
                tokio_util::sync::CancellationToken::new(),
            )
            .await
            .unwrap()
            .wait_for_completion()
            .await;
        assert_eq!(primary.request_count(), 1);
        assert_eq!(fallback.request_count(), 0);
        assert_ne!(
            runtime.run_record(None, run).await.unwrap().unwrap().state,
            RunState::Completed
        );
        runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    }
}

#[tokio::test]
async fn cancelling_a_held_provider_never_dispatches_fallback() {
    let root = tempfile::tempdir().unwrap();
    let started = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    let primary = Arc::new(
        ScriptedProvider::new(vec![vec![Err(ProviderError::Transient)]])
            .with_gate(started.clone(), release),
    );
    let fallback = Arc::new(ScriptedProvider::new(vec![text_turn("Recovered")]));
    let providers = [("primary", primary.clone()), ("fallback", fallback.clone())];
    let routes = providers
        .iter()
        .map(|(name, _)| {
            Route::new(
                RouteId::from(*name),
                ProviderId::from(*name),
                "https://example.invalid",
                "scripted-model",
                None,
            )
        })
        .collect();
    let registrations = providers
        .into_iter()
        .map(|(name, adapter)| ProviderRegistration {
            id: ProviderId::from(name),
            name: name.into(),
            adapter,
        })
        .collect();
    let runtime = Runtime::new(
        Store::open(root.path().join("store.sqlite")).unwrap(),
        root.path().join("artifacts"),
        routes,
        registrations,
    )
    .unwrap();
    runtime
        .set_initial_host_provider_route_settings(HostProviderRouteSettings {
            default_route: Some(RouteId::from("primary")),
            configured_routes: vec![RouteId::from("primary"), RouteId::from("fallback")],
            ..HostProviderRouteSettings::default()
        })
        .unwrap();
    let run = RunId::new();
    let input = message(run, runtime.hull_seat_id());
    let sending = runtime.clone();
    let task = tokio::spawn(async move {
        sending
            .send_to_seat_with_cancellation(input, tokio_util::sync::CancellationToken::new())
            .await?
            .wait_for_completion()
            .await
    });
    tokio::time::timeout(std::time::Duration::from_secs(30), started.notified())
        .await
        .unwrap();
    runtime.cancel(run).await.unwrap();
    assert!(task.await.unwrap().is_err());
    assert_eq!(primary.request_count(), 1);
    assert_eq!(fallback.request_count(), 0);
    let record = runtime.run_record(None, run).await.unwrap().unwrap();
    assert_eq!(record.state, RunState::Cancelled);
    assert_eq!(record.attempt.get(), 1);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn exhausted_routes_fail_without_retrying_any_provider() {
    let root = tempfile::tempdir().unwrap();
    let (runtime, primary, fallback) = runtime(
        root.path(),
        vec![vec![Err(ProviderError::Transient)]],
        vec![vec![Err(ProviderError::RateLimited { retry_after: None })]],
    );
    let run = RunId::new();
    let _result = runtime
        .send_to_seat_with_cancellation(
            message(run, runtime.hull_seat_id()),
            tokio_util::sync::CancellationToken::new(),
        )
        .await
        .unwrap()
        .wait_for_completion()
        .await;
    assert_eq!(primary.request_count(), 1);
    assert_eq!(fallback.request_count(), 1);
    let record = runtime.run_record(None, run).await.unwrap().unwrap();
    assert_eq!(record.attempt.get(), 2);
    assert_eq!(record.state, RunState::Failed);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn failed_notice_does_not_advance_or_dispatch_the_fallback() {
    let root = tempfile::tempdir().unwrap();
    let (runtime, primary, fallback) = runtime(
        root.path(),
        vec![vec![Err(ProviderError::Transient)]],
        vec![text_turn("Recovered")],
    );
    let connection = rusqlite::Connection::open(root.path().join("store.sqlite")).unwrap();
    connection
        .execute_batch(
            "CREATE TRIGGER reject_fallback_notice BEFORE INSERT ON transcripts
         WHEN NEW.attempt = 2 BEGIN SELECT RAISE(ABORT, 'injected notice failure'); END;",
        )
        .unwrap();
    let run = RunId::new();
    let delivery = runtime
        .send_to_seat_with_cancellation(
            message(run, runtime.hull_seat_id()),
            tokio_util::sync::CancellationToken::new(),
        )
        .await
        .unwrap();
    assert!(delivery.wait_for_completion().await.is_err());
    let record = runtime.run_record(None, run).await.unwrap().unwrap();
    assert_eq!(record.attempt.get(), 1);
    assert_eq!(record.route_id, "primary");
    assert_eq!(record.state, RunState::Failed);
    assert_eq!(primary.request_count(), 1);
    assert_eq!(fallback.request_count(), 0);
    let transcript = runtime
        .transcript_content_page(None, run, None, 100, 65536)
        .await
        .unwrap();
    assert!(!transcript.blocks.iter().any(|block| {
        block.message.content().iter().any(|content| {
            matches!(
                content, ContentBlock::Text { text } if text.contains("Hull couldn't get a response from scripted-model")
            )
        })
    }));
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
