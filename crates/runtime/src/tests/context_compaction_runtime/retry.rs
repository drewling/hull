use super::*;

#[tokio::test]
async fn context_window_rejection_after_tool_dispatch_does_not_replay_or_compact() {
    let root = tempfile::tempdir().unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let observed_requests = Arc::new(Mutex::new(Vec::new()));
    let schema_value = serde_json::json!({
        "type": "object",
        "properties": {"text": {"type": "string"}},
        "required": ["text"],
        "additionalProperties": false
    });
    let tool_calls = Arc::new(AtomicUsize::new(0));
    let runtime = test_runtime_with_tools(
        root.path(),
        Arc::new(CountingCompactionProvider {
            calls: calls.clone(),
            count_mode: Arc::new(AtomicUsize::new(0)),
            observed_requests: observed_requests.clone(),
            options: CompactionProviderOptions {
                context_window_call: Some(1),
                transient_summary_call: None,
                fixed_input_tokens: Some(100),
                saved_plan: None,
                plan_read_started: Arc::new(AtomicUsize::new(0)),
            },
        }),
        vec![ToolRegistration::new(Arc::new(LargeOutputTool {
            schema: ToolSchema {
                name: "echo".into(),
                version: 1,
                schema_hash: ContentHash::sha256(&serde_json::to_vec(&schema_value).unwrap()),
                schema: schema_value,
            },
            calls: tool_calls.clone(),
        }))],
    );
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    create_project_and_task(&runtime, project, seat, task).await;

    let result = runtime
        .submit(RuntimeCommand::Generate {
            command_id: CommandId::new(),
            run: RunId::new(),
            attempt: AttemptId::new(),
            task,
            scope: Scope::new(project, None, None).unwrap(),
            owner: seat,
            route: RouteId::from("scripted-route"),
            route_source: SourceRevision::new(
                ProjectRelativePath::new("route.toml").unwrap(),
                ContentHash::sha256(b"route"),
            ),
            messages: vec![Message::new(
                MessageId::new(),
                Role::User,
                vec![ContentBlock::Text {
                    text: "run the requested tool".into(),
                }],
            )],
            effort: None,
            max_output_tokens: Some(1024),
        })
        .await;

    assert!(
        matches!(&result, Err(RuntimeError::Provider(error))
            if error.failure_kind() == hull_providers::FailureKind::ContextWindowExceeded),
        "the original context-window failure should be returned: {result:?}"
    );
    assert_eq!(
        calls.load(Ordering::SeqCst),
        2,
        "do not retry after dispatch"
    );
    assert_eq!(tool_calls.load(Ordering::SeqCst), 1);
    assert!(observed_requests.lock().unwrap().iter().all(|request| {
        !request.iter().any(|message| {
            message.content().iter().any(|block| {
                matches!(block, ContentBlock::Text { text } if text.contains("Summarize the supplied conversation"))
            })
        })
    }));
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
