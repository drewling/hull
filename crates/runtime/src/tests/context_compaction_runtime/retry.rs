use super::*;

#[tokio::test]
async fn context_window_rejection_after_tool_dispatch_compacts_and_retries_without_replaying() {
    const COUNTS: usize = 0;
    const CANNOT_COUNT: usize = 2;
    for count_mode in [COUNTS, CANNOT_COUNT] {
        assert_rejection_compacts_and_retries(count_mode, false).await;
    }
    assert_rejection_compacts_and_retries(COUNTS, true).await;
}

async fn assert_rejection_compacts_and_retries(count_mode: usize, still_too_long: bool) {
    let root = tempfile::tempdir().unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let observed_requests = Arc::new(Mutex::new(Vec::new()));
    let counted_requests = Arc::new(Mutex::new(Vec::new()));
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
            counted_requests: counted_requests.clone(),
            options: CompactionProviderOptions {
                context_window_calls: if still_too_long {
                    vec![1, 3]
                } else {
                    vec![1, 4]
                },
                second_tool_call: Some(3),
                transient_summary_call: None,
                fail_after_summary: false,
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
    rusqlite::Connection::open(root.path().join("store.sqlite")).unwrap()
        .execute("UPDATE user_profile SET text='Prefers concise reports', rewrite_required=0 WHERE singleton=1", []).unwrap();
    let policy = runtime.away_policy().await.unwrap();
    runtime
        .set_presence(hull_core::SetPresenceInput {
            actor: hull_core::Actor::User,
            expected_revision: policy.revision,
            mode: hull_core::PresenceMode::Away,
            interval: Some(hull_core::AwayIntervalId::new()),
        })
        .await
        .unwrap();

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

    if still_too_long {
        assert!(result.unwrap_err().is_context_limit());
        assert_eq!(calls.load(Ordering::SeqCst), 4, "one summary and one retry");
        assert_eq!(tool_calls.load(Ordering::SeqCst), 1);
        runtime.shutdown(ShutdownMode::Drain).await.unwrap();
        return;
    }
    result.unwrap();
    assert_eq!(
        calls.load(Ordering::SeqCst),
        7,
        "two tool calls and two rejected requests, each followed by a summary"
    );
    assert_eq!(
        tool_calls.load(Ordering::SeqCst),
        2,
        "neither tool is replayed"
    );
    {
        let counted = counted_requests.lock().unwrap();
        for sent in observed_requests.lock().unwrap().iter() {
            assert!(
                counted.contains(sent),
                "every sent request was counted in the same form"
            );
            let text = format!("{sent:?}");
            if text.contains("Summarize the supplied conversation") {
                assert!(!text.contains("Prefers concise reports"));
            } else {
                assert!(text.contains("Prefers concise reports"));
            }
        }
    }
    assert!(observed_requests.lock().unwrap().iter().any(|request| {
        request.iter().any(|message| {
            message.content().iter().any(|block| {
                matches!(block, ContentBlock::Text { text } if text.contains("Summarize the supplied conversation"))
            })
        })
    }));
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn oversized_first_input_stops_without_replaying() {
    let root = tempfile::tempdir().unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let observed = Arc::new(Mutex::new(Vec::new()));
    let (runtime, tool_calls, _) =
        compaction_runtime_with_tool(root.path(), calls.clone(), observed, Some(0), Some(100));
    let (project, seat, task) = (ProjectId::new(), SeatId::new(), TaskId::new());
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
            vec![Message::from_text(Role::User, "x".repeat(100_000))],
            None,
        )
        .await;
    assert!(result.is_err());
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(tool_calls.load(Ordering::SeqCst), 0);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
