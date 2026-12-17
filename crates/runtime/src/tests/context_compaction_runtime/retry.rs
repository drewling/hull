use super::*;

#[tokio::test]
async fn context_window_rejection_after_tool_dispatch_compacts_and_retries_without_replaying() {
    const COUNTS: usize = 0;
    const CANNOT_COUNT: usize = 2;
    for count_mode in [COUNTS, CANNOT_COUNT] {
        assert_rejection_compacts_and_retries(count_mode).await;
    }
}

async fn assert_rejection_compacts_and_retries(count_mode: usize) {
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
            count_mode: Arc::new(AtomicUsize::new(count_mode)),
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
        .generate(
            seat,
            crate::SeatMessageExecution {
                run: RunId::new(),
                work: Some((Scope::new(project, None, None).unwrap(), task)),
                route: RouteId::from("scripted-route"),
                max_output_tokens: Some(1024),
            },
            vec![Message::from_text(Role::User, "run the requested tool")],
            None,
        )
        .await;

    result.unwrap();
    assert_eq!(
        calls.load(Ordering::SeqCst),
        4,
        "tool proposal, rejected request, summary, retry"
    );
    assert_eq!(
        tool_calls.load(Ordering::SeqCst),
        1,
        "the tool is not replayed"
    );
    assert!(observed_requests.lock().unwrap().iter().any(|request| {
        request.iter().any(|message| {
            message.content().iter().any(|block| {
                matches!(block, ContentBlock::Text { text } if text.contains("Summarize the supplied conversation"))
            })
        })
    }));
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
