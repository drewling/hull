use super::*;

#[tokio::test]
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
                {"type": "command", "command": "exit 2"},
                {"type": "command", "command": "kill -TERM $$"}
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
            counted_requests: Arc::default(),
            options: CompactionProviderOptions {
                context_window_calls: Vec::new(),
                second_tool_call: None,
                transient_summary_call: None,
                fail_after_summary: false,
                fixed_input_tokens: None,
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
    let run: RunId = serde_json::from_value(input["session_id"].clone()).unwrap();
    let history = runtime.load_transcript_history(run).await.unwrap();
    let audit = serde_json::to_string(&history).unwrap();
    assert!(history.iter().any(|message| {
        message.role() == Role::HookNote
            && message.content().iter().any(|block| {
                matches!(
                    block,
                    ContentBlock::Text { text } if text.starts_with("PreCompact: context prepared")
                )
            })
    }));
    assert!(audit.contains("PRESERVE_HOOK_GUIDANCE"));
    assert!(audit.contains("PreCompact hook failed (exit 2)"));
    assert!(audit.contains("PreCompact hook failed (terminated by signal)"));
    {
        let requests = observed.lock().unwrap();
        let summary_request = serde_json::to_string(&requests[1]).unwrap();
        let continuation_request = serde_json::to_string(&requests[2]).unwrap();
        assert!(summary_request.contains("PRESERVE_HOOK_GUIDANCE"));
        assert!(!continuation_request.contains("PRESERVE_HOOK_GUIDANCE"));
        assert!(!summary_request.contains("hook_note"));
        assert!(!summary_request.contains("PreCompact hook failed (exit 2)"));
        assert!(!continuation_request.contains("hook_note"));
        assert!(!continuation_request.contains("PreCompact hook failed (exit 2)"));
    }
    let projected = crate::generation_activation::transcript_without_builtin_prompt(&history)
        .into_iter()
        .collect::<Vec<_>>();
    assert!(
        projected
            .iter()
            .any(|message| message.role() == Role::HookNote)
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
