use super::*;

#[tokio::test]
async fn traversal_project_write_is_rejected_without_changing_files() {
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("project");
    fs::create_dir_all(&project_root).unwrap();
    let provider = tool_then_done(
        "project.write_file",
        serde_json::json!({
            "path": "../outside.txt",
            "content": "must not escape",
            "expected_hash": null
        }),
    );
    let project = ProjectId::new();
    let runtime = test_runtime_with_tools(
        root.path(),
        provider.clone(),
        vec![ToolRegistration::project_file_write(
            project,
            project_root.clone(),
        )],
    );
    let seat = SeatId::new();
    let task = TaskId::new();
    let run = RunId::new();
    create_project_and_task(&runtime, project, seat, task).await;
    let result = generate_command(
        &runtime,
        CommandId::new(),
        run,
        task,
        Scope::new(project, None, None).unwrap(),
        seat,
        MessageId::new(),
        "write outside",
        Some(64),
    )
    .await;
    assert!(
        result.is_ok(),
        "invalid arguments are returned as a tool error"
    );
    let transcript = runtime.load_transcript_history(run).await.unwrap();
    assert!(transcript.iter().any(|message| {
        message.content().iter().any(|block| {
            matches!(block, ContentBlock::ToolResult(result)
                if matches!(result.outcome(), ToolOutcome::Error { code, .. } if code == "invalid_tool_arguments"))
        })
    }));
    assert_eq!(provider.request_count(), 2);
    assert!(provider.requests(|requests| has_tool_result(&requests[1])));
    assert!(!project_root.parent().unwrap().join("outside.txt").exists());
}

#[tokio::test]
async fn project_glob_returns_matching_files_inside_its_project() {
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("project");
    fs::create_dir_all(&project_root).unwrap();
    fs::write(project_root.join("inside.txt"), "ordinary content").unwrap();
    let provider = tool_then_done("project.glob", serde_json::json!({"pattern": "*.txt"}));
    let project = ProjectId::new();
    let runtime = test_runtime_with_tools(
        root.path(),
        provider.clone(),
        vec![ToolRegistration::project_glob(project, project_root)],
    );
    let seat = SeatId::new();
    let task = TaskId::new();
    let run = RunId::new();
    create_project_and_task(&runtime, project, seat, task).await;
    generate_command(
        &runtime,
        CommandId::new(),
        run,
        task,
        Scope::new(project, None, None).unwrap(),
        seat,
        MessageId::new(),
        "find files",
        Some(64),
    )
    .await
    .unwrap();
    let transcript = runtime.load_transcript_history(run).await.unwrap();
    assert!(transcript.iter().flat_map(Message::content).any(|block| matches!(block,
        ContentBlock::ToolResult(result) if matches!(result.outcome(), ToolOutcome::Success { content } if content.iter().any(|block| matches!(block, ContentBlock::Text { text } if text.contains("inside.txt"))))
    )));
    assert_eq!(provider.request_count(), 2);
}

#[tokio::test]
async fn project_glob_rejects_traversal_pattern_before_search() {
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("project");
    fs::create_dir_all(&project_root).unwrap();
    fs::write(root.path().join("outside.txt"), "must not be disclosed").unwrap();
    let provider = tool_then_done(
        "project.glob",
        serde_json::json!({"pattern": "../outside.txt"}),
    );
    let project = ProjectId::new();
    let runtime = test_runtime_with_tools(
        root.path(),
        provider.clone(),
        vec![ToolRegistration::project_glob(project, project_root)],
    );
    let seat = SeatId::new();
    let task = TaskId::new();
    let run = RunId::new();
    create_project_and_task(&runtime, project, seat, task).await;
    generate_command(
        &runtime,
        CommandId::new(),
        run,
        task,
        Scope::new(project, None, None).unwrap(),
        seat,
        MessageId::new(),
        "find files",
        Some(64),
    )
    .await
    .unwrap();
    let transcript = runtime.load_transcript_history(run).await.unwrap();
    assert!(transcript.iter().flat_map(Message::content).any(|block| matches!(block,
        ContentBlock::ToolResult(result) if matches!(result.outcome(), ToolOutcome::Error { code, .. } if code == "invalid_tool_arguments")
    )));
    assert_eq!(provider.request_count(), 2);
    assert!(!format!("{transcript:?}").contains("must not be disclosed"));
}

#[tokio::test]
async fn foreign_project_glob_is_denied_without_disclosing_files() {
    let root = tempfile::tempdir().unwrap();
    let foreign_root = root.path().join("foreign");
    fs::create_dir_all(&foreign_root).unwrap();
    fs::write(foreign_root.join("private.txt"), "foreign content").unwrap();
    let provider = tool_then_done("project.glob", serde_json::json!({"pattern": "*"}));
    let project = ProjectId::new();
    let runtime = test_runtime_with_tools(
        root.path(),
        provider.clone(),
        vec![ToolRegistration::project_glob(
            ProjectId::new(),
            foreign_root,
        )],
    );
    let seat = SeatId::new();
    let task = TaskId::new();
    let run = RunId::new();
    create_project_and_task(&runtime, project, seat, task).await;
    generate_command(
        &runtime,
        CommandId::new(),
        run,
        task,
        Scope::new(project, None, None).unwrap(),
        seat,
        MessageId::new(),
        "find files",
        Some(64),
    )
    .await
    .unwrap();
    let transcript = runtime.load_transcript_history(run).await.unwrap();
    assert!(transcript.iter().flat_map(Message::content).any(|block| matches!(block,
        ContentBlock::ToolResult(result) if matches!(result.outcome(), ToolOutcome::Denied { .. })
    )));
    assert_eq!(provider.request_count(), 2);
    assert!(!format!("{transcript:?}").contains("private.txt"));
}

#[tokio::test]
async fn malformed_tool_argument_fragments_never_dispatch_the_tool() {
    let root = tempfile::tempdir().unwrap();
    let mut malformed = tool_turn("file-call-1", "echo", serde_json::json!({"text": "hello"}));
    malformed[1] = Ok(ProviderEvent::ToolCallArgumentsDelta {
        index: 0,
        fragment: "{".into(),
    });
    let provider = Arc::new(ScriptedProvider::new(vec![malformed, text_turn("done")]));
    let tool_calls = Arc::new(AtomicUsize::new(0));
    let project = ProjectId::new();
    let schema_value = serde_json::json!({
        "type": "object",
        "properties": {"text": {"type": "string"}},
        "required": ["text"],
        "additionalProperties": false
    });
    let runtime = test_runtime_with_tools(
        root.path(),
        provider.clone(),
        vec![ToolRegistration::new(Arc::new(EchoTool {
            schema: ToolSchema {
                name: "echo".into(),
                version: 1,
                schema_hash: ContentHash::sha256(&serde_json::to_vec(&schema_value).unwrap()),
                schema: schema_value,
            },
            calls: tool_calls.clone(),
        }))],
    );
    let seat = SeatId::new();
    let task = TaskId::new();
    let run = RunId::new();
    create_project_and_task(&runtime, project, seat, task).await;
    let result = generate_command(
        &runtime,
        CommandId::new(),
        run,
        task,
        Scope::new(project, None, None).unwrap(),
        seat,
        MessageId::new(),
        "malformed tool arguments",
        Some(32),
    )
    .await;
    assert!(matches!(
        result,
        Err(RuntimeError::Provider(ProviderError::Protocol))
    ));
    assert_eq!(provider.request_count(), 1);
    assert_eq!(tool_calls.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn tool_schema_min_length_is_enforced_before_dispatch() {
    let root = tempfile::tempdir().unwrap();
    let provider = tool_then_done("echo", serde_json::json!({"text": ""}));
    let tool_calls = Arc::new(AtomicUsize::new(0));
    let project = ProjectId::new();
    let schema_value = serde_json::json!({
        "type": "object",
        "properties": {"text": {"type": "string", "minLength": 3}},
        "required": ["text"],
        "additionalProperties": false
    });
    let runtime = test_runtime_with_tools(
        root.path(),
        provider.clone(),
        vec![ToolRegistration::new(Arc::new(EchoTool {
            schema: ToolSchema {
                name: "echo".into(),
                version: 1,
                schema_hash: ContentHash::sha256(&serde_json::to_vec(&schema_value).unwrap()),
                schema: schema_value,
            },
            calls: tool_calls.clone(),
        }))],
    );
    let seat = SeatId::new();
    let task = TaskId::new();
    let run = RunId::new();
    create_project_and_task(&runtime, project, seat, task).await;
    let result = generate_command(
        &runtime,
        CommandId::new(),
        run,
        task,
        Scope::new(project, None, None).unwrap(),
        seat,
        MessageId::new(),
        "invoke with invalid schema value",
        Some(32),
    )
    .await;
    assert!(result.is_ok());
    assert_eq!(provider.request_count(), 2);
    assert!(provider.requests(|requests| has_tool_result(&requests[1])));
    assert_eq!(tool_calls.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn unknown_tool_call_returns_error_and_continues() {
    let root = tempfile::tempdir().unwrap();
    let mut proposal = tool_turn(
        "unknown-tool-call",
        "unregistered_tool",
        serde_json::json!({}),
    );
    proposal.insert(1, Ok(ProviderEvent::ToolCallNotRequested { index: 0 }));
    let provider = Arc::new(ScriptedProvider::new(vec![
        proposal,
        text_turn("recovered"),
    ]));
    let project = ProjectId::new();
    let schema_value = serde_json::json!({
        "type": "object",
        "properties": {"text": {"type": "string"}},
        "required": ["text"],
        "additionalProperties": false
    });
    let runtime = test_runtime_with_tools(
        root.path(),
        provider.clone(),
        vec![ToolRegistration::new(Arc::new(EchoTool {
            schema: ToolSchema {
                name: "echo".into(),
                version: 1,
                schema_hash: ContentHash::sha256(&serde_json::to_vec(&schema_value).unwrap()),
                schema: schema_value,
            },
            calls: Arc::new(AtomicUsize::new(0)),
        }))],
    );
    let seat = SeatId::new();
    let task = TaskId::new();
    let run = RunId::new();
    create_project_and_task(&runtime, project, seat, task).await;

    let result = generate_command(
        &runtime,
        CommandId::new(),
        run,
        task,
        Scope::new(project, None, None).unwrap(),
        seat,
        MessageId::new(),
        "call an unavailable tool",
        Some(32),
    )
    .await;
    assert!(result.is_ok());
    assert_eq!(provider.request_count(), 2);
    assert!(provider.requests(|requests| {
        requests[1]
            .messages
            .iter()
            .flat_map(Message::content)
            .any(|block| {
                matches!(block, ContentBlock::ToolResult(result)
                if matches!(result.outcome(), ToolOutcome::Error { code, message }
                    if code == "tool_unavailable"
                        && message.contains("echo")
                        && !message.contains("unregistered_tool")))
            })
    }));
}

#[tokio::test]
async fn duplicate_provider_call_ids_reject_the_complete_proposal_set_before_dispatch() {
    let root = tempfile::tempdir().unwrap();
    let call = (
        "same-native-call",
        "echo",
        serde_json::json!({"text": "hello"}),
    );
    let provider = Arc::new(ScriptedProvider::new(vec![tool_calls_turn(&[
        call.clone(),
        call,
    ])]));
    let tool_calls = Arc::new(AtomicUsize::new(0));
    let project = ProjectId::new();
    let schema_value = serde_json::json!({
        "type": "object",
        "properties": {"text": {"type": "string"}},
        "required": ["text"],
        "additionalProperties": false
    });
    let runtime = test_runtime_with_tools(
        root.path(),
        provider.clone(),
        vec![ToolRegistration::new(Arc::new(EchoTool {
            schema: ToolSchema {
                name: "echo".into(),
                version: 1,
                schema_hash: ContentHash::sha256(&serde_json::to_vec(&schema_value).unwrap()),
                schema: schema_value,
            },
            calls: tool_calls.clone(),
        }))],
    );
    let seat = SeatId::new();
    let task = TaskId::new();
    let run = RunId::new();
    create_project_and_task(&runtime, project, seat, task).await;
    let result = generate_command(
        &runtime,
        CommandId::new(),
        run,
        task,
        Scope::new(project, None, None).unwrap(),
        seat,
        MessageId::new(),
        "ambiguous native IDs",
        Some(32),
    )
    .await;
    assert!(matches!(
        result,
        Err(RuntimeError::Provider(ProviderError::Protocol))
    ));
    assert_eq!(provider.request_count(), 1);
    assert_eq!(tool_calls.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn cancelled_tool_cancels_the_run() {
    let root = tempfile::tempdir().unwrap();
    let provider = tool_then_done("echo", serde_json::json!({"text": "hello"}));
    let schema_value = serde_json::json!({
        "type": "object",
        "properties": {"text": {"type": "string"}},
        "required": ["text"],
        "additionalProperties": false
    });
    let project = ProjectId::new();
    let runtime = test_runtime_with_tools(
        root.path(),
        provider.clone(),
        vec![ToolRegistration::new(Arc::new(CancelledTool {
            schema: ToolSchema {
                name: "echo".into(),
                version: 1,
                schema_hash: ContentHash::sha256(&serde_json::to_vec(&schema_value).unwrap()),
                schema: schema_value,
            },
        }))],
    );
    let seat = SeatId::new();
    let task = TaskId::new();
    let run = RunId::new();
    create_project_and_task(&runtime, project, seat, task).await;
    let result = generate_command(
        &runtime,
        CommandId::new(),
        run,
        task,
        Scope::new(project, None, None).unwrap(),
        seat,
        MessageId::new(),
        "invoke tool",
        Some(32),
    )
    .await;
    assert!(matches!(
        result,
        Err(RuntimeError::Provider(ProviderError::Cancelled))
    ));
    assert_eq!(provider.request_count(), 1);
    let events = runtime
        .events_after(project, EventCursor::ZERO)
        .await
        .unwrap()
        .events;
    assert!(events.iter().any(|envelope| matches!(
        envelope.event,
        hull_core::DomainEvent::RunTransitioned {
            run: event_run,
            state: RunState::Cancelled,
        } if event_run == run
    )));
}

#[tokio::test]
async fn failed_start_attempt_is_terminalized_releases_owner_and_keeps_seat() {
    let root = tempfile::tempdir().unwrap();
    let provider = Arc::new(ScriptedProvider::new(vec![durable_answer()]));
    let runtime = test_runtime_with(root.path(), provider.clone());
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    create_project_and_task(&runtime, project, seat, task).await;
    let scope = Scope::new(project, None, None).unwrap();
    let failed_run = RunId::new();
    let admission = runtime
        .store_call(move |store| {
            store.admit_generate(
                CommandId::new(),
                &hull_store::NewRun {
                    id: failed_run,
                    target: hull_core::RunTarget::Project {
                        project: scope.project(),
                        task,
                    },
                    seat,
                    route_id: "route".to_owned(),
                    model: "model".to_owned(),
                },
                hull_store::GenerateAdmissionOptions::default(),
            )
        })
        .await;
    let admission = admission.unwrap();

    runtime
        .cleanup_failed_attempt_admission(project, failed_run, admission.context.owner)
        .await
        .unwrap();

    let after_failure = runtime.seat_view_snapshot(project, 10).await.unwrap();
    assert_eq!(
        after_failure.seats.len(),
        1,
        "failed start admission keeps the project's native seat"
    );

    let events = runtime
        .events_after(project, EventCursor::ZERO)
        .await
        .unwrap()
        .events;
    assert!(events.iter().any(|envelope| matches!(
        envelope.event,
        hull_core::DomainEvent::RunTransitioned {
            run,
            state: RunState::Failed,
        } if run == failed_run
    )));

    generate_command(
        &runtime,
        CommandId::new(),
        RunId::new(),
        task,
        Scope::new(project, None, None).unwrap(),
        seat,
        MessageId::new(),
        "following run",
        Some(16),
    )
    .await
    .unwrap();
    assert_eq!(provider.request_count(), 1);
}
