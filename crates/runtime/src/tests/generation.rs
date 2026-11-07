use super::*;

#[tokio::test]
async fn public_facade_persists_generation_usage_and_transcript_and_replays_cursor() {
    let root = tempfile::tempdir().unwrap();
    let runtime = test_runtime(root.path());
    let mut output = runtime.subscribe_provisional();
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    create_project_and_task(&runtime, project, seat, task).await;
    let scope = Scope::new(project, None, None).unwrap();
    let source = SourceRevision::new(
        ProjectRelativePath::new("route.toml").unwrap(),
        ContentHash::sha256(b"route"),
    );
    let first = runtime
        .submit(RuntimeCommand::Generate {
            command_id: CommandId::new(),
            run: RunId::new(),
            attempt: AttemptId::new(),
            task,
            scope,
            owner: seat,
            route: RouteId::from("scripted-route"),
            route_source: source,
            messages: vec![Message::new(
                MessageId::new(),
                Role::User,
                vec![ContentBlock::Text {
                    text: "question".into(),
                }],
            )],
            effort: None,
            max_output_tokens: Some(32),
        })
        .await
        .unwrap();
    assert!(first.last_cursor.is_some());
    let mut provisional = Vec::new();
    while let Ok(item) = output.try_recv() {
        provisional.push(item);
    }
    assert_eq!(
        provisional
            .iter()
            .map(|event| event.text.as_str())
            .collect::<String>(),
        "durable answer"
    );
    let snapshot = runtime.snapshot(project).await.unwrap();
    assert_eq!(snapshot.tasks.len(), 1);
    let events = runtime
        .events_after(project, EventCursor::ZERO)
        .await
        .unwrap();
    assert!(events.events.iter().any(|event| matches!(
        event.event,
        hull_core::DomainEvent::RunTransitioned {
            state: RunState::Completed,
            ..
        }
    )));
    assert!(
        events
            .events
            .iter()
            .any(|event| matches!(event.event, hull_core::DomainEvent::UsageRecorded { .. }))
    );
    assert_eq!(first.first_cursor, first.last_cursor);
    assert!(first.last_cursor.unwrap() < events.next_cursor);
    let after_last = runtime
        .events_after(project, events.next_cursor)
        .await
        .unwrap();
    assert_eq!(after_last.events.len(), 0);
    assert_eq!(after_last.next_cursor, events.next_cursor);
    let report = runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    assert_eq!(report.still_running, 0);
}

#[tokio::test]
async fn configured_seat_turn_limit_runs_one_tools_off_landing_call() {
    let root = tempfile::tempdir().unwrap();
    let provider_calls = Arc::new(AtomicUsize::new(0));
    let landing_call_had_no_tools = Arc::new(AtomicBool::new(false));
    let tool_calls = Arc::new(AtomicUsize::new(0));
    let schema_value = serde_json::json!({
        "type": "object",
        "properties": {"text": {"type": "string"}},
        "required": ["text"],
        "additionalProperties": false
    });
    let tool = ToolRegistration::new(Arc::new(EchoTool {
        schema: ToolSchema {
            name: "echo".into(),
            version: 1,
            schema_hash: ContentHash::sha256(&serde_json::to_vec(&schema_value).unwrap()),
            schema: schema_value,
        },
        calls: tool_calls.clone(),
    }));
    let runtime = test_runtime_with_tools(
        root.path(),
        Arc::new(TurnLimitProvider {
            calls: provider_calls.clone(),
            tool_rounds: 1,
            final_call_had_no_tools: landing_call_had_no_tools.clone(),
            final_call_proposes_tool: true,
        }),
        vec![tool],
    );
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    create_project_and_task(&runtime, project, seat, task).await;
    runtime
        .set_seat_turn_limit(seat, SeatTurnLimit::Limited(1))
        .await
        .unwrap();
    assert_eq!(
        runtime.seat_turn_limit(seat).await.unwrap(),
        Some(SeatTurnLimit::Limited(1))
    );

    let run = RunId::new();
    let result = runtime
        .submit(generate_command(
            CommandId::new(),
            run,
            AttemptId::new(),
            task,
            Scope::new(project, None, None).unwrap(),
            seat,
            MessageId::new(),
            "do one action",
            Some(64),
        ))
        .await;

    assert!(matches!(result, Err(RuntimeError::ToolRoundLimit)));
    assert_eq!(provider_calls.load(Ordering::SeqCst), 2);
    assert_eq!(tool_calls.load(Ordering::SeqCst), 1);
    assert!(landing_call_had_no_tools.load(Ordering::SeqCst));

    assert_max_turn_stop_is_resumable(&runtime, project, run).await;

    let events = runtime
        .events_after(project, EventCursor::ZERO)
        .await
        .unwrap()
        .events;
    let transcript_paths = events
        .into_iter()
        .filter_map(|event| match event.event {
            hull_core::DomainEvent::TranscriptCommitted {
                run: committed_run,
                artifact,
                ..
            } if committed_run == run => Some(artifact.path),
            _ => None,
        })
        .collect::<Vec<_>>();
    let transcript_messages = transcript_paths
        .into_iter()
        .map(|path| {
            let bytes = fs::read(root.path().join("artifacts").join(path.as_str())).unwrap();
            serde_json::from_slice::<Message>(&bytes).unwrap()
        })
        .collect::<Vec<_>>();
    assert!(transcript_messages.iter().any(|message| {
        message.role() == Role::System
            && message.content().iter().any(|block| {
                matches!(
                    block,
                    ContentBlock::Text { text }
                        if text.contains("turn limit reached")
                            && text.contains("1 tool call")
                            && text.contains("none were dispatched")
                )
            })
    }));
}

async fn assert_max_turn_stop_is_resumable(runtime: &Runtime, project: ProjectId, run: RunId) {
    let stopped_run = runtime.run_record(project, run).await.unwrap().unwrap();
    assert_eq!(stopped_run.state, RunState::Interrupted);
    let inbox = runtime
        .decision_inbox_page(
            &DecisionReadContext::for_local_user(vec![project]).unwrap(),
            DecisionInboxFilter::WaitingOnYou,
            None,
            100,
        )
        .await
        .unwrap();
    assert_eq!(inbox.decisions.len(), 1);
    assert_eq!(inbox.decisions[0].source_run, Some(run));
    assert!(inbox.decisions[0].request.question.contains("turn limit"));
}

#[tokio::test]
async fn unattended_generation_runs_past_twenty_rounds_without_an_explicit_limit() {
    let root = tempfile::tempdir().unwrap();
    let provider_calls = Arc::new(AtomicUsize::new(0));
    let final_call_had_no_tools = Arc::new(AtomicBool::new(true));
    let tool_calls = Arc::new(AtomicUsize::new(0));
    let schema_value = serde_json::json!({
        "type": "object",
        "properties": {"text": {"type": "string"}},
        "required": ["text"],
        "additionalProperties": false
    });
    let tool = ToolRegistration::new(Arc::new(EchoTool {
        schema: ToolSchema {
            name: "echo".into(),
            version: 1,
            schema_hash: ContentHash::sha256(&serde_json::to_vec(&schema_value).unwrap()),
            schema: schema_value,
        },
        calls: tool_calls.clone(),
    }));
    let runtime = test_runtime_with_tools(
        root.path(),
        Arc::new(TurnLimitProvider {
            calls: provider_calls.clone(),
            tool_rounds: 21,
            final_call_had_no_tools: final_call_had_no_tools.clone(),
            final_call_proposes_tool: false,
        }),
        vec![tool],
    );
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    create_project_and_task(&runtime, project, seat, task).await;
    assert_eq!(runtime.seat_turn_limit(seat).await.unwrap(), None);

    let result = runtime
        .submit(generate_command(
            CommandId::new(),
            RunId::new(),
            AttemptId::new(),
            task,
            Scope::new(project, None, None).unwrap(),
            seat,
            MessageId::new(),
            "continue working",
            Some(64),
        ))
        .await;

    assert!(result.is_ok());
    assert_eq!(provider_calls.load(Ordering::SeqCst), 22);
    assert_eq!(tool_calls.load(Ordering::SeqCst), 21);
    assert!(!final_call_had_no_tools.load(Ordering::SeqCst));
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn public_generate_replay_returns_original_receipt_without_lease_leak() {
    let root = tempfile::tempdir().unwrap();
    let provider_calls = Arc::new(AtomicUsize::new(0));
    let runtime = test_runtime_with(
        root.path(),
        Arc::new(ScriptedProvider {
            calls: Some(provider_calls.clone()),
        }),
    );
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let run = RunId::new();
    let attempt = AttemptId::new();
    let command_id = CommandId::new();
    let message_id = MessageId::new();
    let scope = Scope::new(project, None, None).unwrap();
    create_project_and_task(&runtime, project, seat, task).await;

    let first = runtime
        .submit(generate_command(
            command_id,
            run,
            attempt,
            task,
            scope,
            seat,
            message_id,
            "same request",
            Some(32),
        ))
        .await
        .unwrap();
    let cursor_after_first = runtime.snapshot(project).await.unwrap().cursor;
    assert_eq!(provider_calls.load(Ordering::SeqCst), 1);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    drop(runtime);

    // Reopening the same SQLite database proves replay state is durable, not an in-memory cache.
    let runtime = Runtime::new(
        Store::open(root.path().join("store.sqlite")).unwrap(),
        root.path().join("artifacts"),
        vec![],
        vec![],
    )
    .unwrap();
    let replay = runtime
        .submit(generate_command(
            command_id,
            run,
            attempt,
            task,
            scope,
            seat,
            message_id,
            "same request",
            Some(32),
        ))
        .await
        .unwrap();
    assert_eq!(replay, first);
    assert_eq!(
        runtime.snapshot(project).await.unwrap().cursor,
        cursor_after_first
    );
    assert_eq!(provider_calls.load(Ordering::SeqCst), 1);

    let changed_payload = runtime
        .submit(generate_command(
            command_id,
            run,
            attempt,
            task,
            scope,
            seat,
            message_id,
            "changed request",
            Some(32),
        ))
        .await;
    assert!(matches!(
        changed_payload,
        Err(RuntimeError::Store(StoreError::CommandPayloadConflict))
    ));
    assert_eq!(
        runtime.snapshot(project).await.unwrap().cursor,
        cursor_after_first
    );
    assert_eq!(provider_calls.load(Ordering::SeqCst), 1);

    let changed_limit = runtime
        .submit(generate_command(
            command_id,
            run,
            attempt,
            task,
            scope,
            seat,
            message_id,
            "same request",
            Some(33),
        ))
        .await;
    assert!(matches!(
        changed_limit,
        Err(RuntimeError::Store(StoreError::CommandPayloadConflict))
    ));
    assert_eq!(
        runtime.snapshot(project).await.unwrap().cursor,
        cursor_after_first
    );
    assert_eq!(provider_calls.load(Ordering::SeqCst), 1);

    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    drop(runtime);
    let runtime = test_runtime_with(
        root.path(),
        Arc::new(ScriptedProvider {
            calls: Some(provider_calls.clone()),
        }),
    );
    let next = runtime
        .submit(generate_command(
            CommandId::new(),
            RunId::new(),
            AttemptId::new(),
            task,
            scope,
            seat,
            MessageId::new(),
            "next request",
            Some(32),
        ))
        .await;
    assert!(next.is_ok(), "subsequent run failed after replay: {next:?}");
    assert_eq!(provider_calls.load(Ordering::SeqCst), 2);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    drop(runtime);
}
