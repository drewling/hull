use super::*;

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn automatic_compaction_records_non_veto_hooks_and_keeps_context_out_of_generation() {
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("project");
    let user_data = root.path().join("user");
    fs::create_dir_all(&project_root).unwrap();
    fs::create_dir_all(&user_data).unwrap();
    fs::write(project_root.join("hooks.json"), serde_json::to_vec(&serde_json::json!({
        "hooks": {"PreCompact": [
            {"matcher": "manual", "hooks": [{"type": "command", "command": "touch manual-ran"}]},
            {"matcher": "auto", "hooks": [
                {"type": "command", "command": "cat > hook-input; printf x >> hook-count; printf '{}' > hooks.json; printf '%s' '{\"hookSpecificOutput\":{\"hookEventName\":\"PreCompact\",\"additionalContext\":\"PRESERVE_HOOK_GUIDANCE\"}}'"},
                {"type": "command", "command": "exit 2"}
            ]}
        ]}
    })).unwrap()).unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let observed = Arc::new(Mutex::new(Vec::new()));
    let tool_calls = Arc::new(AtomicUsize::new(0));
    let schema = serde_json::json!({"type":"object","properties":{"text":{"type":"string"}},"required":["text"],"additionalProperties":false});
    let runtime = test_runtime_with_hooks_and_tools(
        root.path(),
        &project_root,
        &user_data,
        Arc::new(CountingCompactionProvider {
            calls: calls.clone(),
            count_mode: Arc::new(AtomicUsize::new(0)),
            observed_requests: observed.clone(),
            options: CompactionProviderOptions {
                context_window_call: None,
                transient_summary_call: None,
                fixed_input_tokens: None,
                context_window_after_tool_start: false,
                saved_plan: None,
                plan_read_started: Arc::new(AtomicUsize::new(0)),
            },
        }),
        vec![ToolRegistration::new(Arc::new(LargeOutputTool {
            schema: ToolSchema {
                name: "echo".into(),
                version: 1,
                schema_hash: ContentHash::sha256(&serde_json::to_vec(&schema).unwrap()),
                schema,
            },
            calls: tool_calls.clone(),
        }))],
    )
    .await;
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    create_project_and_task(&runtime, project, seat, task).await;
    generate_with_compaction_fixture(&runtime, project, seat, task)
        .await
        .unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 3);
    assert_eq!(tool_calls.load(Ordering::SeqCst), 1);
    assert_eq!(
        fs::read_to_string(project_root.join("hook-count")).unwrap(),
        "x"
    );
    assert!(!project_root.join("manual-ran").exists());
    let input: serde_json::Value =
        serde_json::from_slice(&fs::read(project_root.join("hook-input")).unwrap()).unwrap();
    assert_eq!(input["trigger"], "auto");
    assert_eq!(input["hook_event_name"], "PreCompact");
    assert!(input["custom_instructions"].is_null());
    assert!(input.get("source_prefix_hash").is_none());
    let run: RunId = serde_json::from_value(input["session_id"].clone()).unwrap();
    let history = runtime.load_transcript_history(run).await.unwrap();
    let audit = serde_json::to_string(&history).unwrap();
    assert!(audit.contains("hull_hook.PreCompactContext:"));
    assert!(audit.contains("PRESERVE_HOOK_GUIDANCE"));
    assert!(audit.contains("process_exit_2"));
    assert!(!audit.contains("source_prefix_hash"));
    {
        let requests = observed.lock().unwrap();
        assert!(
            serde_json::to_string(&requests[1])
                .unwrap()
                .contains("PRESERVE_HOOK_GUIDANCE")
        );
        assert!(
            !serde_json::to_string(&requests[2])
                .unwrap()
                .contains("PRESERVE_HOOK_GUIDANCE")
        );
        assert!(
            !serde_json::to_string(&requests[1])
                .unwrap()
                .contains("hull_hook.PreCompact")
        );
    }
    let hook_calls = crate::hook_runtime::hook_audit_call_ids(&history);
    let projected = crate::generation_activation::transcript_without_builtin_prompt(&history)
        .into_iter()
        .filter(|message| !crate::hook_runtime::is_hook_audit_message(message, &hook_calls))
        .collect::<Vec<_>>();
    assert!(
        !serde_json::to_string(&projected)
            .unwrap()
            .contains("PRESERVE_HOOK_GUIDANCE")
    );
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    let reopened = test_runtime(root.path());
    assert_eq!(
        reopened.load_transcript_history(run).await.unwrap(),
        history
    );
    assert_eq!(
        fs::read_to_string(project_root.join("hook-count")).unwrap(),
        "x"
    );
    reopened.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn automatic_compaction_retry_does_not_repeat_precompact_side_effects() {
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("project");
    let user_data = root.path().join("user");
    fs::create_dir_all(&project_root).unwrap();
    fs::create_dir_all(&user_data).unwrap();
    fs::write(
        project_root.join("hooks.json"),
        serde_json::to_vec(&serde_json::json!({
            "hooks": {"PreCompact": [{
                "matcher": "auto",
                "hooks": [{
                    "type": "command",
                    "command": "printf x >> hook-count; printf '%s' '{\"hookSpecificOutput\":{\"hookEventName\":\"PreCompact\",\"additionalContext\":\"PRESERVE_HOOK_GUIDANCE\"}}'"
                }]
            }]}
        }))
        .unwrap(),
    )
    .unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let observed = Arc::new(Mutex::new(Vec::new()));
    let runtime = test_runtime_with_hooks_and_tools(
        root.path(),
        &project_root,
        &user_data,
        Arc::new(CountingCompactionProvider {
            calls: calls.clone(),
            count_mode: Arc::new(AtomicUsize::new(0)),
            observed_requests: observed.clone(),
            options: CompactionProviderOptions {
                context_window_call: Some(1),
                transient_summary_call: Some(0),
                fixed_input_tokens: None,
                context_window_after_tool_start: false,
                saved_plan: None,
                plan_read_started: Arc::new(AtomicUsize::new(0)),
            },
        }),
        vec![],
    )
    .await;
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    create_project_and_task(&runtime, project, seat, task).await;
    let run = seed_interrupted_compaction_run_with_history(
        &runtime,
        project,
        seat,
        task,
        vec![
            Message::new(
                MessageId::new(),
                Role::Assistant,
                vec![ContentBlock::Text {
                    text: "older durable answer ".repeat(1_200),
                }],
            ),
            Message::new(
                MessageId::new(),
                Role::Assistant,
                vec![ContentBlock::Text {
                    text: "recent durable answer ".repeat(1_200),
                }],
            ),
        ],
        false,
    )
    .await;
    let result = runtime
        .submit(RuntimeCommand::RetryInterrupted {
            command_id: CommandId::new(),
            project,
            run,
            attempt: AttemptId::new(),
            messages: vec![Message::new(
                MessageId::new(),
                Role::User,
                vec![ContentBlock::Text {
                    text: "continue from durable history".into(),
                }],
            )],
            max_output_tokens: Some(1024),
        })
        .await;
    assert!(
        result.is_ok(),
        "generation result: {result:?}; provider calls: {}",
        calls.load(Ordering::SeqCst)
    );

    assert_eq!(
        calls.load(Ordering::SeqCst),
        4,
        "failed summary, context-window retry, summary, answer"
    );
    assert_eq!(
        fs::read_to_string(project_root.join("hook-count")).unwrap(),
        "x"
    );
    {
        let requests = observed.lock().unwrap();
        assert_eq!(requests.len(), 4);
        for index in [0, 2] {
            assert!(
                serde_json::to_string(&requests[index])
                    .unwrap()
                    .contains("PRESERVE_HOOK_GUIDANCE")
            );
        }
    }
    let history = runtime.load_transcript_history(run).await.unwrap();
    let audit = serde_json::to_string(&history).unwrap();
    assert_eq!(audit.matches("hull_hook.PreCompactContext:").count(), 1);
    assert!(audit.contains("PRESERVE_HOOK_GUIDANCE"));
    assert!(!audit.contains("source_prefix_hash"));
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
