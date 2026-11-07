use super::*;

#[cfg(unix)]
#[tokio::test]
async fn stop_exit_two_runs_one_continuation_with_the_authored_reason() {
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("project");
    let user_data_dir = root.path().join("user-data");
    std::fs::create_dir_all(&project_root).unwrap();
    std::fs::create_dir_all(&user_data_dir).unwrap();
    let hooks_config = serde_json::json!({
        "hooks": {
            "Stop": [{
                "hooks": [{
                    "type": "command",
                    "command": "cat >> stop-inputs.jsonl; printf '\\n' >> stop-inputs.jsonl; printf '%s' '{\"hookSpecificOutput\":{\"hookEventName\":\"Stop\",\"decision\":\"continue\",\"reason\":\"Finish the acceptance test.\"}}'; exit 2"
                }]
            }]
        }
    });
    write_hook_config(&project_root, &hooks_config);
    let provider_calls = Arc::new(AtomicUsize::new(0));
    let saw_reason = Arc::new(AtomicBool::new(false));
    let runtime = test_runtime_with_hooks(
        root.path(),
        &project_root,
        &user_data_dir,
        Arc::new(StopContinuationProvider {
            calls: provider_calls.clone(),
            saw_reason: saw_reason.clone(),
        }),
    )
    .await;
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let run = RunId::new();
    create_project_and_task(&runtime, project, seat, task).await;

    runtime
        .submit(generate_command(
            CommandId::new(),
            run,
            AttemptId::new(),
            task,
            Scope::new(project, None, None).unwrap(),
            seat,
            MessageId::new(),
            "Run the requested check",
            Some(64),
        ))
        .await
        .unwrap();

    let transcript_text = runtime
        .inner
        .store
        .lock()
        .unwrap()
        .as_ref()
        .unwrap()
        .transcripts_for_run(run)
        .unwrap()
        .iter()
        .filter_map(|record| {
            let path = root
                .path()
                .join("artifacts")
                .join(record.artifact.path.as_str());
            std::fs::read(path)
                .ok()
                .and_then(|bytes| serde_json::from_slice::<Message>(&bytes).ok())
        })
        .flat_map(|message| message.content().to_vec())
        .map(|block| format!("{block:?}"))
        .collect::<Vec<_>>();
    assert_eq!(
        provider_calls.load(Ordering::SeqCst),
        2,
        "transcript: {transcript_text:?}"
    );
    assert!(
        saw_reason.load(Ordering::SeqCst),
        "transcript: {transcript_text:?}"
    );
    let hook_inputs = std::fs::read_to_string(project_root.join("stop-inputs.jsonl")).unwrap();
    let inputs = hook_inputs
        .lines()
        .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
        .collect::<Vec<_>>();
    assert_eq!(inputs.len(), 2);
    assert_eq!(inputs[0]["stop_hook_active"], false);
    assert_eq!(inputs[1]["stop_hook_active"], true);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[cfg(unix)]
#[allow(
    clippy::too_many_lines,
    reason = "This public Runtime journey proves PostToolUse sees and follows a persisted real tool result."
)]
async fn run_post_tool_use_feedback_case(fail_after_tool: bool) {
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("project");
    let user_data_dir = root.path().join("user-data");
    std::fs::create_dir_all(&project_root).unwrap();
    std::fs::create_dir_all(&user_data_dir).unwrap();
    let hooks_config = serde_json::json!({
        "hooks": {
            "PostToolUse": [{
                "matcher": "echo",
                "hooks": [{
                    "type": "command",
                    "command": "printf '%s' '{\"hookSpecificOutput\":{\"hookEventName\":\"PostToolUse\",\"additionalContext\":\"POST_TOOL_FEEDBACK\"}}'"
                }]
            }]
        }
    });
    write_hook_config(&project_root, &hooks_config);
    let schema_value = serde_json::json!({
        "type": "object",
        "properties": {"text": {"type": "string"}},
        "required": ["text"],
        "additionalProperties": false
    });
    let tool_calls = Arc::new(AtomicUsize::new(0));
    let tool = ToolRegistration::new(Arc::new(EchoTool {
        schema: ToolSchema {
            name: "echo".into(),
            version: 1,
            schema_hash: ContentHash::sha256(&serde_json::to_vec(&schema_value).unwrap()),
            schema: schema_value,
        },
        calls: tool_calls.clone(),
    }));
    let provider_calls = Arc::new(AtomicUsize::new(0));
    let saw_feedback = Arc::new(AtomicBool::new(false));
    let runtime = test_runtime_with_hooks_and_tools(
        root.path(),
        &project_root,
        &user_data_dir,
        Arc::new(PostToolFeedbackProvider {
            calls: provider_calls.clone(),
            saw_feedback: saw_feedback.clone(),
            fail_after_tool,
        }),
        vec![tool],
    )
    .await;
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let run = RunId::new();
    create_project_and_task(&runtime, project, seat, task).await;

    let result = runtime
        .submit(generate_command(
            CommandId::new(),
            run,
            AttemptId::new(),
            task,
            Scope::new(project, None, None).unwrap(),
            seat,
            MessageId::new(),
            "Call echo",
            Some(64),
        ))
        .await;

    assert_eq!(provider_calls.load(Ordering::SeqCst), 2);
    assert_eq!(tool_calls.load(Ordering::SeqCst), 1);
    if fail_after_tool {
        assert!(matches!(
            result,
            Err(RuntimeError::Provider(ProviderError::MaxTokens {
                max_output_tokens: 64
            }))
        ));
    } else {
        result.unwrap();
    }
    let records = runtime
        .inner
        .store
        .lock()
        .unwrap()
        .as_ref()
        .unwrap()
        .transcripts_for_run(run)
        .unwrap();
    let messages = records
        .iter()
        .map(|record| {
            let bytes = std::fs::read(
                root.path()
                    .join("artifacts")
                    .join(record.artifact.path.as_str()),
            )
            .unwrap();
            serde_json::from_slice::<Message>(&bytes).unwrap()
        })
        .collect::<Vec<_>>();
    assert!(
        messages.iter().any(|message| {
            message.content().iter().any(|block| {
                matches!(block, ContentBlock::ToolCall(call) if call.name() == "hull_hook.PostToolUse")
            })
        }),
        "PostToolUse handler invocation was not recorded"
    );
    assert!(
        saw_feedback.load(Ordering::SeqCst),
        "provider did not receive feedback; transcript: {messages:#?}"
    );
    let result_index = messages
        .iter()
        .position(|message| {
            message
                .content()
                .iter()
                .any(|block| matches!(block, ContentBlock::ToolResult(_)))
        })
        .unwrap();
    let feedback_index = messages
        .iter()
        .position(|message| {
            message.content().iter().any(|block| {
                matches!(block, ContentBlock::Text { text } if text.contains("POST_TOOL_FEEDBACK"))
            })
        })
        .unwrap();
    assert!(result_index < feedback_index);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[cfg(unix)]
#[tokio::test]
async fn post_tool_use_feedback_reaches_provider_after_result_is_recorded() {
    run_post_tool_use_feedback_case(false).await;
}

#[cfg(unix)]
#[tokio::test]
async fn max_tokens_failure_after_tool_result_keeps_recorded_result() {
    run_post_tool_use_feedback_case(true).await;
}
