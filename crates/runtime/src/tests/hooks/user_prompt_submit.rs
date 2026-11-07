use super::*;

#[tokio::test]
async fn user_prompt_submit_json_block_prevents_provider_dispatch() {
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("project");
    let user_data_dir = root.path().join("user-data");
    std::fs::create_dir_all(&project_root).unwrap();
    std::fs::create_dir_all(&user_data_dir).unwrap();
    let block_output = serde_json::json!({
        "decision": "block",
        "reason": "Prompt policy denied this request"
    })
    .to_string()
    .replace('\'', "'\\''");
    let command = format!("cat >/dev/null; printf '%s' '{block_output}'");
    let config = serde_json::json!({
        "hooks": {
            "UserPromptSubmit": [{
                "hooks": [{"type": "command", "command": command}]
            }]
        }
    });
    write_hook_config(&user_data_dir, &config);

    let requests = Arc::new(Mutex::new(Vec::new()));
    let runtime = test_runtime_with_hooks(
        root.path(),
        &project_root,
        &user_data_dir,
        Arc::new(PromptCaptureProvider {
            requests: requests.clone(),
        }),
    )
    .await;
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let run_id = RunId::new();
    create_project_and_task(&runtime, project, seat, task).await;
    runtime
        .submit(generate_command(
            CommandId::new(),
            run_id,
            AttemptId::new(),
            task,
            Scope::new(project, None, None).unwrap(),
            seat,
            MessageId::new(),
            "This prompt must be vetoed",
            Some(32),
        ))
        .await
        .unwrap();

    assert!(
        requests.lock().unwrap().is_empty(),
        "JSON block from UserPromptSubmit must veto before the model provider is called"
    );
    let transcript = runtime.load_transcript_history(run_id).await.unwrap();
    assert!(transcript.iter().any(|message| {
        message.content().iter().any(|block| {
            matches!(block, ContentBlock::Text { text }
                if text == "hull_hook.UserPromptSubmitComplete: vetoed")
        })
    }));
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn user_prompt_submit_context_with_secret_word_reaches_provider_unchanged() {
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("project");
    let user_data_dir = root.path().join("user-data");
    fs::create_dir_all(&project_root).unwrap();
    fs::create_dir_all(&user_data_dir).unwrap();
    let additional_context = "This ordinary context mentions secret behavior for the agent.";
    let output = serde_json::json!({
        "hookSpecificOutput": {
            "hookEventName": "UserPromptSubmit",
            "additionalContext": additional_context
        }
    })
    .to_string();
    write_hook_config(
        &user_data_dir,
        &serde_json::json!({
            "hooks": {
                "UserPromptSubmit": [{
                    "hooks": [{
                        "type": "command",
                        "command": format!("cat >/dev/null; printf '%s' '{output}'")
                    }]
                }]
            }
        }),
    );

    let requests = Arc::new(Mutex::new(Vec::new()));
    let runtime = test_runtime_with_hooks(
        root.path(),
        &project_root,
        &user_data_dir,
        Arc::new(PromptCaptureProvider {
            requests: requests.clone(),
        }),
    )
    .await;
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let run_id = RunId::new();
    create_project_and_task(&runtime, project, seat, task).await;
    runtime
        .submit(generate_command(
            CommandId::new(),
            run_id,
            AttemptId::new(),
            task,
            Scope::new(project, None, None).unwrap(),
            seat,
            MessageId::new(),
            "Use the hook context",
            Some(32),
        ))
        .await
        .unwrap();

    assert!(requests.lock().unwrap().iter().flatten().any(|message| {
        message.content().iter().any(|block| {
            matches!(block, ContentBlock::Text { text } if text.contains(additional_context))
        })
    }));
    let transcript = runtime.load_transcript_history(run_id).await.unwrap();
    assert!(transcript.iter().flat_map(Message::content).any(|block| {
        let ContentBlock::ToolResult(result) = block else {
            return false;
        };
        let ToolOutcome::Success { content } = result.outcome() else {
            return false;
        };
        content.iter().any(|block| {
            matches!(block, ContentBlock::Text { text }
                if text.contains("[redacted sensitive hook output]")
                    && !text.contains(additional_context))
        })
    }));
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn user_prompt_submit_failure_reports_status_and_redacts_stderr() {
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("project");
    let user_data_dir = root.path().join("user-data");
    fs::create_dir_all(&project_root).unwrap();
    fs::create_dir_all(&user_data_dir).unwrap();
    write_hook_config(
        &user_data_dir,
        &serde_json::json!({
            "hooks": {
                "UserPromptSubmit": [{
                    "hooks": [{
                        "type": "command",
                        "command": "printf '%s' '{}'; printf '%s\\n' 'API_TOKEN=TOPSECRET' >&2; exit 7"
                    }]
                }]
            }
        }),
    );

    let requests = Arc::new(Mutex::new(Vec::new()));
    let runtime = test_runtime_with_hooks(
        root.path(),
        &project_root,
        &user_data_dir,
        Arc::new(PromptCaptureProvider {
            requests: requests.clone(),
        }),
    )
    .await;
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let run_id = RunId::new();
    create_project_and_task(&runtime, project, seat, task).await;
    let result = runtime
        .submit(generate_command(
            CommandId::new(),
            run_id,
            AttemptId::new(),
            task,
            Scope::new(project, None, None).unwrap(),
            seat,
            MessageId::new(),
            "Exercise hook failure diagnostics",
            Some(32),
        ))
        .await;

    let Err(RuntimeError::HookFailed(detail)) = result else {
        panic!("expected a detailed UserPromptSubmit hook failure");
    };
    assert!(detail.contains("exit Some(7)"));
    assert!(detail.contains("[redacted sensitive hook output]"));
    assert!(!detail.contains("TOPSECRET"));
    assert!(requests.lock().unwrap().is_empty());
    let transcript = runtime.load_transcript_history(run_id).await.unwrap();
    assert!(transcript.iter().any(|message| {
        message.content().iter().any(|block| {
            matches!(block, ContentBlock::Text { text }
                if text.contains("Hook diagnostic")
                    && text.contains("exit Some(7)")
                    && text.contains("[redacted sensitive hook output]")
                    && !text.contains("TOPSECRET"))
        })
    }));
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
#[allow(
    clippy::too_many_lines,
    reason = "This Runtime journey checks hook output handling, failed-run finalization, and the next turn."
)]
async fn user_prompt_submit_empty_output_continues_and_invalid_json_fails_only_its_turn() {
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("project");
    let user_data_dir = root.path().join("user-data");
    fs::create_dir_all(&project_root).unwrap();
    fs::create_dir_all(&user_data_dir).unwrap();

    write_hook_config(
        &user_data_dir,
        &serde_json::json!({
            "hooks": {
                "UserPromptSubmit": [{
                    "hooks": [{"type": "command", "command": "cat >/dev/null"}]
                }]
            }
        }),
    );
    let requests = Arc::new(Mutex::new(Vec::new()));
    let runtime = test_runtime_with_hooks(
        root.path(),
        &project_root,
        &user_data_dir,
        Arc::new(PromptCaptureProvider {
            requests: requests.clone(),
        }),
    )
    .await;
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    create_project_and_task(&runtime, project, seat, task).await;

    let empty_output = runtime
        .submit(generate_command(
            CommandId::new(),
            RunId::new(),
            AttemptId::new(),
            task,
            Scope::new(project, None, None).unwrap(),
            seat,
            MessageId::new(),
            "Continue after empty hook output",
            Some(32),
        ))
        .await;
    assert!(
        empty_output.is_ok(),
        "empty output should continue: {empty_output:?}"
    );
    assert_eq!(requests.lock().unwrap().len(), 1);

    write_hook_config(
        &user_data_dir,
        &serde_json::json!({
            "hooks": {
                "UserPromptSubmit": [{
                    "hooks": [{"type": "command", "command": "printf '%s' 'not-json'"}]
                }]
            }
        }),
    );
    let malformed_run = RunId::new();
    let malformed_attempt = AttemptId::new();
    let malformed_output = runtime
        .submit(generate_command(
            CommandId::new(),
            malformed_run,
            malformed_attempt,
            task,
            Scope::new(project, None, None).unwrap(),
            seat,
            MessageId::new(),
            "Fail this turn on malformed hook output",
            Some(32),
        ))
        .await;
    assert!(matches!(
        malformed_output,
        Err(RuntimeError::HookFailed(detail)) if detail.contains("not valid JSON")
    ));
    assert_eq!(requests.lock().unwrap().len(), 1);
    let failed = runtime
        .store_call(move |store| {
            store.generation_retry_snapshot(project, malformed_run, malformed_attempt)
        })
        .await
        .unwrap();
    assert_eq!(
        failed.run.expect("run record exists").state,
        RunState::Failed
    );
    assert_eq!(
        failed
            .requested_attempt
            .expect("attempt record exists")
            .state,
        AttemptState::Failed
    );

    write_hook_config(
        &user_data_dir,
        &serde_json::json!({
            "hooks": {
                "UserPromptSubmit": [{
                    "hooks": [{"type": "command", "command": "printf '%s' '{}'"}]
                }]
            }
        }),
    );
    let following_turn = runtime
        .submit(generate_command(
            CommandId::new(),
            RunId::new(),
            AttemptId::new(),
            task,
            Scope::new(project, None, None).unwrap(),
            seat,
            MessageId::new(),
            "Continue on a new turn",
            Some(32),
        ))
        .await;
    assert!(
        following_turn.is_ok(),
        "new turn should proceed: {following_turn:?}"
    );
    assert_eq!(requests.lock().unwrap().len(), 2);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[cfg(unix)]
#[tokio::test]
async fn user_prompt_submit_hook_receives_prompt_beyond_64_kib() {
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("project");
    let user_data_dir = root.path().join("user-data");
    fs::create_dir_all(&project_root).unwrap();
    fs::create_dir_all(&user_data_dir).unwrap();
    write_hook_config(
        &user_data_dir,
        &serde_json::json!({
            "hooks": {
                "UserPromptSubmit": [{
                    "hooks": [{"type": "command", "command": "cat > hook-input; printf '%s' '{}'"}]
                }]
            }
        }),
    );

    let requests = Arc::new(Mutex::new(Vec::new()));
    let runtime = test_runtime_with_hooks(
        root.path(),
        &project_root,
        &user_data_dir,
        Arc::new(PromptCaptureProvider {
            requests: requests.clone(),
        }),
    )
    .await;
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let run_id = RunId::new();
    let prompt = "p".repeat(96 * 1024);
    create_project_and_task(&runtime, project, seat, task).await;
    let submission = runtime
        .submit(generate_command(
            CommandId::new(),
            run_id,
            AttemptId::new(),
            task,
            Scope::new(project, None, None).unwrap(),
            seat,
            MessageId::new(),
            &prompt,
            Some(32),
        ))
        .await;

    assert!(
        submission.is_ok(),
        "large-prompt hook submission failed: {submission:?}"
    );
    let hook_input: serde_json::Value =
        serde_json::from_slice(&fs::read(project_root.join("hook-input")).unwrap()).unwrap();
    assert_eq!(hook_input["prompt"].as_str(), Some(prompt.as_str()));
    assert_eq!(requests.lock().unwrap().len(), 1);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn user_prompt_submit_is_not_replayed_when_same_run_reopens() {
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("project");
    let user_data_dir = root.path().join("user-data");
    fs::create_dir_all(&project_root).unwrap();
    fs::create_dir_all(&user_data_dir).unwrap();
    let marker_path = root.path().join("prompt-hook-count");
    let command = format!(
        "cat >/dev/null; printf '{{}}'; printf x >> '{}'",
        marker_path.display()
    );
    let config = serde_json::json!({
        "hooks": {
            "UserPromptSubmit": [{
                "hooks": [{"type": "command", "command": command}]
            }]
        }
    });
    write_hook_config(&user_data_dir, &config);
    let requests = Arc::new(Mutex::new(Vec::new()));
    let adapter = Arc::new(PromptCaptureProvider {
        requests: requests.clone(),
    });
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let run = RunId::new();
    let attempt = AttemptId::new();
    let command_id = CommandId::new();
    let message_id = MessageId::new();
    let first =
        test_runtime_with_hooks(root.path(), &project_root, &user_data_dir, adapter.clone()).await;
    create_project_and_task(&first, project, seat, task).await;
    first
        .submit(generate_command(
            command_id,
            run,
            attempt,
            task,
            Scope::new(project, None, None).unwrap(),
            seat,
            message_id,
            "Continue this run",
            Some(32),
        ))
        .await
        .unwrap();
    assert_eq!(fs::read_to_string(&marker_path).unwrap(), "x");
    first.shutdown(ShutdownMode::Drain).await.unwrap();
    drop(first);

    let reopened =
        test_runtime_with_hooks(root.path(), &project_root, &user_data_dir, adapter).await;
    reopened
        .submit(generate_command(
            command_id,
            run,
            attempt,
            task,
            Scope::new(project, None, None).unwrap(),
            seat,
            message_id,
            "Continue this run",
            Some(32),
        ))
        .await
        .unwrap();
    assert_eq!(
        fs::read_to_string(&marker_path).unwrap(),
        "x",
        "replaying the same durable run after Runtime restart must not invoke UserPromptSubmit twice"
    );
    assert_eq!(requests.lock().unwrap().len(), 1);
    reopened.shutdown(ShutdownMode::Drain).await.unwrap();
}
