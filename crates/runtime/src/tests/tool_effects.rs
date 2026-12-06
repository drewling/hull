use super::*;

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
