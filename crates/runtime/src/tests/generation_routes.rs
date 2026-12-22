use super::*;

async fn eof_after_prefix(prefix: Vec<Result<ProviderEvent, ProviderError>>, retries: bool) {
    let root = tempfile::tempdir().unwrap();
    let provider = Arc::new(ScriptedProvider::new(vec![
        prefix
            .into_iter()
            .chain(std::iter::once(Err(ProviderError::Transient)))
            .collect(),
        durable_answer(),
    ]));
    let runtime = test_runtime_with(root.path(), provider.clone());
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let run = RunId::new();
    create_project_and_task(&runtime, project, seat, task).await;

    let result = run_task(&runtime, run, project, task, seat, "answer", 16).await;

    if retries {
        result.unwrap();
        assert_eq!(provider.request_count(), 2);
        assert_eq!(
            runtime
                .run_record(Some(project), run)
                .await
                .unwrap()
                .unwrap()
                .state,
            RunState::Completed
        );
    } else {
        assert!(matches!(
            result,
            Err(RuntimeError::Provider(ProviderError::Transient))
        ));
        assert_eq!(provider.request_count(), 1);
        assert_eq!(
            runtime
                .run_record(Some(project), run)
                .await
                .unwrap()
                .unwrap()
                .state,
            RunState::Failed
        );
    }
}

#[tokio::test(start_paused = true)]
async fn eof_retry_matches_the_visible_streamed_activity() {
    eof_after_prefix(vec![Ok(ProviderEvent::TextDelta(String::new()))], true).await;
    eof_after_prefix(
        vec![Ok(ProviderEvent::ReasoningSummaryDelta("summary".into()))],
        false,
    )
    .await;
    eof_after_prefix(vec![Ok(ProviderEvent::TextDelta("partial".into()))], false).await;
    eof_after_prefix(
        vec![Ok(ProviderEvent::ToolCallStarted {
            index: 0,
            provider_call_id: ProviderCallId::new("started-tool").unwrap(),
            name: "project.read_file".into(),
        })],
        false,
    )
    .await;
}

#[tokio::test(start_paused = true)]
async fn lost_stream_retries_after_completed_tool_and_stops_after_exhaustion() {
    let root = tempfile::tempdir().unwrap();
    let lost = || {
        vec![
            Ok(ProviderEvent::TextDelta("partial".into())),
            Ok(ProviderEvent::ToolCallStarted {
                index: 0,
                provider_call_id: ProviderCallId::new("unfinished").unwrap(),
                name: "echo".into(),
            }),
            Err(ProviderError::Reported {
                message: "connection lost".into(),
                source: Box::new(ProviderError::StreamEndedDuringToolCall),
            }),
        ]
    };
    let provider = Arc::new(ScriptedProvider::new(vec![
        lost(),
        tool_turn("once", "echo", serde_json::json!({"text": "effect"})),
        lost(),
        lost(),
        lost(),
        lost(),
        lost(),
        durable_answer(),
    ]));
    let calls = Arc::new(AtomicUsize::new(0));
    let schema = serde_json::json!({
        "type": "object", "properties": {"text": {"type": "string"}},
        "required": ["text"], "additionalProperties": false
    });
    let runtime = test_runtime_with_tools(
        root.path(),
        provider.clone(),
        vec![ToolRegistration::new(Arc::new(EchoTool {
            schema: ToolSchema {
                name: "echo".into(),
                version: 1,
                schema_hash: ContentHash::sha256(&serde_json::to_vec(&schema).unwrap()),
                schema,
            },
            calls: calls.clone(),
        }))],
    );
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let run = RunId::new();
    create_project_and_task(&runtime, project, seat, task).await;
    let error = run_task(&runtime, run, project, task, seat, "answer", 16)
        .await
        .unwrap_err();
    let RuntimeError::Provider(error) = error else {
        panic!("expected provider failure")
    };
    assert!(
        error
            .response_reason()
            .contains("send a message here to continue")
    );
    assert_eq!(provider.request_count(), 7);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert!(
        provider.requests(|requests| requests[2..7].iter().all(|request| request
            .messages
            .iter()
            .flat_map(Message::content)
            .any(|block| matches!(block, ContentBlock::ToolResult(_)))))
    );
    assert!(
        runtime
            .load_transcript_history(run)
            .await
            .unwrap()
            .iter()
            .flat_map(Message::content)
            .any(|block| matches!(block, ContentBlock::ToolResult(_)))
    );
    run_task(
        &runtime,
        RunId::new(),
        project,
        task,
        seat,
        "continue the same work",
        16,
    )
    .await
    .unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert!(provider.requests(|requests| {
        requests
            .last()
            .unwrap()
            .messages
            .iter()
            .flat_map(Message::content)
            .any(|block| matches!(block, ContentBlock::ToolResult(_)))
    }));
    runtime.shutdown(crate::ShutdownMode::Drain).await.unwrap();
    drop(runtime);
    let store = Store::open(root.path().join("store.sqlite")).unwrap();
    let record = store.run_record(Some(project), run).unwrap().unwrap();
    assert_eq!(
        record.error.as_deref(),
        Some(error.response_reason().as_str())
    );
}

#[tokio::test]
async fn incomplete_provider_event_preserves_reported_usage_without_transcript() {
    let root = tempfile::tempdir().unwrap();
    let runtime = test_runtime_with(
        root.path(),
        Arc::new(ScriptedProvider::new(vec![with_usage(
            vec![Ok(ProviderEvent::Incomplete)],
            7,
            3,
        )])),
    );
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let run = RunId::new();
    create_project_and_task(&runtime, project, seat, task).await;
    let result = runtime
        .generate(
            seat,
            crate::SeatMessageExecution {
                run,
                work: Some((Scope::new(project, None, None).unwrap(), task)),
                route: RouteId::from("scripted-route"),
                max_output_tokens: Some(16),
            },
            Vec::new(),
            None,
        )
        .await;
    assert!(matches!(
        result,
        Err(RuntimeError::Provider(ProviderError::IncompleteResponse))
    ));
    let record = runtime
        .run_record(Some(project), run)
        .await
        .unwrap()
        .expect("the incomplete run remains readable");
    assert_eq!(record.state, RunState::Failed);
    let usage = runtime
        .usage_totals(project, hull_core::UsageBy::Seat)
        .await
        .unwrap();
    assert!(
        usage
            .iter()
            .any(|totals| totals.input_tokens == 7 && totals.output_tokens == 3)
    );
    let view = runtime.seat_view_snapshot(project, 10).await.unwrap();
    let seat_usage = view
        .seats
        .iter()
        .find(|view| view.seat == seat)
        .unwrap()
        .usage;
    assert_eq!(
        (seat_usage.responses, seat_usage.priced_responses),
        (1, 0),
        "an unpriced route reaches the seat view as tokens only"
    );
    let transcript = runtime
        .transcript_page(Some(project), run, None, 100, 64 * 1024)
        .await
        .unwrap();
    assert!(transcript.blocks.is_empty());
}

#[tokio::test]
async fn unconfigured_route_is_rejected_before_provider_dispatch_or_run_creation() {
    let root = tempfile::tempdir().unwrap();
    let provider = Arc::new(ScriptedProvider::new(vec![durable_answer()]));
    let runtime = test_runtime_with(root.path(), provider.clone());
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    create_project_and_task(&runtime, project, seat, task).await;
    let run = RunId::new();
    let result = runtime
        .generate(
            seat,
            crate::SeatMessageExecution {
                run,
                work: Some((Scope::new(project, None, None).unwrap(), task)),
                route: RouteId::from("not-configured"),
                max_output_tokens: Some(16),
            },
            Vec::new(),
            None,
        )
        .await;
    assert!(matches!(result, Err(RuntimeError::UnknownRoute)));
    assert_eq!(provider.request_count(), 0);
    assert!(
        runtime
            .run_record(Some(project), run)
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn usage_rows_store_the_uncached_input_the_provider_reported_whatever_the_route_id() {
    let root = tempfile::tempdir().unwrap();
    let runtime = test_runtime_with(
        root.path(),
        Arc::new(ScriptedProvider::new(vec![vec![
            Ok(ProviderEvent::Usage(hull_core::TokenUsage {
                input: 10,
                output: 3,
                cache_read: Some(90),
                cache_write: Some(0),
                cache_write_details: None,
                context_total: None,
            })),
            Ok(ProviderEvent::Incomplete),
        ]])),
    );
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    create_project_and_task(&runtime, project, seat, task).await;
    drop(
        runtime
            .generate(
                seat,
                crate::SeatMessageExecution {
                    run: RunId::new(),
                    work: Some((Scope::new(project, None, None).unwrap(), task)),
                    route: RouteId::from("scripted-route"),
                    max_output_tokens: Some(16),
                },
                Vec::new(),
                None,
            )
            .await,
    );
    let totals = runtime
        .usage_totals(project, hull_core::UsageBy::Seat)
        .await
        .unwrap();
    assert_eq!(
        (totals[0].input_tokens, totals[0].cache_read_tokens),
        (10, 90)
    );
    assert_eq!(totals[0].cache_hit_percent(), Some(90));
}

#[tokio::test]
async fn context_reading_survives_restart_for_selected_model() {
    let root = tempfile::tempdir().unwrap();
    let provider = Arc::new(ScriptedProvider::new(vec![
        with_usage(
            tool_turn("read", "project.glob", serde_json::json!({"pattern": "*"})),
            100,
            3,
        ),
        vec![
            Ok(ProviderEvent::TextDelta("done".into())),
            Ok(ProviderEvent::Completed),
        ],
    ]));
    let project = ProjectId::new();
    let runtime = test_runtime_with_tools(
        root.path(),
        provider,
        vec![ToolRegistration::project_glob(project)],
    );
    let seat = SeatId::new();
    let task = TaskId::new();
    let run = RunId::new();
    create_project_and_task(&runtime, project, seat, task).await;
    runtime
        .request_seat_model_change(
            Some(project),
            seat,
            hull_core::SeatModelRoute::new("scripted-route").unwrap(),
        )
        .await
        .unwrap();
    run_task(&runtime, run, project, task, seat, "hello", 16)
        .await
        .unwrap();
    assert!(
        matches!(runtime.restore_context_usage(Some(project), seat).await.unwrap(),
        Some((id, ContextUsageState::Reported(snapshot))) if id == run && snapshot.tokens.context_total == Some(100))
    );
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    drop(runtime);
    let reopened = test_runtime(root.path());
    let (restored_run, restored) = reopened
        .restore_context_usage(Some(project), seat)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(restored_run, run);
    assert!(
        matches!(restored, ContextUsageState::Reported(snapshot) if snapshot.tokens.context_total == Some(100))
    );
    reopened
        .clear_transcript_context(Some(project), seat)
        .await
        .unwrap();
    assert!(reopened.context_usage(seat).is_none());
    assert!(
        reopened
            .restore_context_usage(Some(project), seat)
            .await
            .unwrap()
            .is_none()
    );
    reopened.shutdown(ShutdownMode::Drain).await.unwrap();
    drop(reopened);
    let reopened = test_runtime(root.path());
    assert!(
        reopened
            .restore_context_usage(Some(project), seat)
            .await
            .unwrap()
            .is_none()
    );
}
