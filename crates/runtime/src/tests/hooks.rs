use super::*;

async fn run_hooked_project_write(
    root: &Path,
    initial_input: serde_json::Value,
    hook_command: &str,
) -> (
    Runtime,
    ProjectId,
    RunId,
    std::path::PathBuf,
    Result<CommandReceipt, RuntimeError>,
) {
    let project_root = root.join("project");
    let user_data_dir = root.join("user-data");
    fs::create_dir_all(&project_root).unwrap();
    fs::create_dir_all(&user_data_dir).unwrap();
    let config = serde_json::json!({
        "hooks": {
            "PreToolUse": [{
                "hooks": [{"type": "command", "command": hook_command}]
            }]
        }
    });
    fs::write(
        user_data_dir.join("hooks.json"),
        serde_json::to_vec(&config).unwrap(),
    )
    .unwrap();
    let fragment = serde_json::to_string(&initial_input).unwrap();
    let provider_calls = Arc::new(AtomicUsize::new(0));
    let saw_result = Arc::new(AtomicBool::new(false));
    let project = ProjectId::new();
    let runtime = test_runtime_with_hooks_and_tools(
        root,
        &project_root,
        &user_data_dir,
        Arc::new(ConfigurableToolProvider {
            calls: provider_calls,
            saw_tool_result: saw_result,
            tool_name: "project.write_file",
            arguments: initial_input,
            fragment,
        }),
        vec![ToolRegistration::project_file_write(
            project,
            project_root.clone(),
        )],
    )
    .await;
    let seat = SeatId::new();
    let task = TaskId::new();
    let run = RunId::new();
    create_project_and_task(&runtime, project, seat, task).await;
    let submission = runtime
        .submit(generate_command(
            CommandId::new(),
            run,
            AttemptId::new(),
            task,
            Scope::new(project, None, None).unwrap(),
            seat,
            MessageId::new(),
            "Write the requested file",
            Some(64),
        ))
        .await;
    (runtime, project, run, project_root, submission)
}

#[cfg(unix)]
#[tokio::test]
#[allow(
    clippy::too_many_lines,
    reason = "This public Runtime journey verifies hook execution, prompt context, and audit isolation together."
)]
async fn session_start_hook_runs_once_preserves_model_context_and_hides_audit_records() {
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("workspace");
    let user_data_dir = root.path().join("user");
    std::fs::create_dir_all(&project_root).unwrap();
    std::fs::create_dir_all(&user_data_dir).unwrap();
    write_hook_config(
        &project_root,
        &serde_json::json!({
            "hooks": {
                "SessionStart": [
                    {
                        "matcher": "startup",
                        "hooks": [{
                            "type": "command",
                            "command": "printf x >> .hook-count; printf '%s' '{\"hookSpecificOutput\":{\"hookEventName\":\"SessionStart\",\"additionalContext\":\"HOOK_SECRET_CONTEXT_MARKER\"}}'"
                        }]
                    },
                    {
                        "matcher": "unsupported-mode",
                        "hooks": [{
                            "type": "command",
                            "command": "printf y >> .hook-count"
                        }]
                    }
                ]
            }
        }),
    );

    let requests = Arc::new(Mutex::new(Vec::new()));
    let route = Route::new(
        RouteId::from("scripted-route"),
        ProviderId::from("scripted"),
        "https://example.invalid",
        "test-model",
        None,
        RouteCapabilities {
            required: BTreeSet::from([Capability::Streaming]).into(),
            available: BTreeSet::from([Capability::Streaming]).into(),
        },
    );
    let runtime = Runtime::new_with_mcp_servers_and_hooks(
        Store::open(root.path().join("store.sqlite")).unwrap(),
        root.path().join("artifacts"),
        vec![route],
        vec![ProviderRegistration {
            id: ProviderId::from("scripted"),
            name: "scripted".to_owned(),
            adapter: Arc::new(PromptCaptureProvider {
                requests: requests.clone(),
            }),
        }],
        Vec::new(),
        Vec::new(),
        Some(crate::hooks::HookConfigPaths {
            user_data_dir,
            project_root: project_root.clone(),
        }),
    )
    .await
    .unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let run = RunId::new();
    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "SessionStart hooks".into(),
            root: Some(project_root.clone()),
        })
        .await
        .unwrap();
    create_test_seat(&runtime, project, seat).await;
    runtime
        .submit(RuntimeCommand::CreateTask {
            command_id: CommandId::new(),
            project,
            task,
            title: "Run startup hook".into(),
            queue_item: QueueItemId::new(),
            owner: seat,
        })
        .await
        .unwrap();
    runtime
        .submit(generate_command(
            CommandId::new(),
            run,
            AttemptId::new(),
            task,
            Scope::new(project, None, None).unwrap(),
            seat,
            MessageId::new(),
            "Start work",
            Some(64),
        ))
        .await
        .unwrap();

    assert_eq!(
        std::fs::read_to_string(project_root.join(".hook-count")).unwrap(),
        "x"
    );
    {
        let requests = requests.lock().unwrap();
        assert!(requests[0].iter().any(|message| {
            message.role() == Role::System
                && message.content().iter().any(|block| {
                    matches!(block, ContentBlock::Text { text }
                        if text == "Context from SessionStart hooks:\nHOOK_SECRET_CONTEXT_MARKER")
                })
        }));
        assert!(requests[0].iter().any(|message| {
            message.content().iter().any(|block| {
                matches!(block, ContentBlock::Text { text } if text.contains("HOOK_SECRET_CONTEXT_MARKER"))
            })
        }));
        assert!(!requests[0].iter().any(|message| {
            message.content().iter().any(|block| {
                matches!(block, ContentBlock::Text { text } if text.contains("unsupported SessionStart matcher was ignored"))
            })
        }));
        assert!(!requests[0].iter().any(|message| {
            message.content().iter().any(|block| match block {
                ContentBlock::ToolCall(call) => call.name() == "hull_hook.SessionStart",
                ContentBlock::ToolResult(_) => true,
                _ => false,
            })
        }));
    }

    let transcript = runtime.load_transcript_history(run).await.unwrap();
    assert!(transcript.iter().any(|message| {
        message.role() == Role::System
            && message.content().iter().any(|block| {
                matches!(block, ContentBlock::Text { text }
                    if text == "Context from SessionStart hooks:\nHOOK_SECRET_CONTEXT_MARKER")
            })
    }));
    assert!(transcript.iter().any(|message| {
        message.content().iter().any(|block| match block {
            ContentBlock::ToolResult(result) => match result.outcome() {
                ToolOutcome::Success { content } => content.iter().any(|block| {
                    matches!(block, ContentBlock::Text { text }
                        if text.contains("[redacted sensitive hook output]")
                            && !text.contains("HOOK_SECRET_CONTEXT_MARKER"))
                }),
                _ => false,
            },
            _ => false,
        })
    }));
}

#[tokio::test]
#[allow(
    clippy::too_many_lines,
    reason = "This Runtime journey checks SessionStart audit and restart behavior together."
)]
async fn session_start_hook_context_is_recorded_and_not_replayed_on_runtime_restart() {
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("project");
    let user_data_dir = root.path().join("user-data");
    std::fs::create_dir_all(&project_root).unwrap();
    std::fs::create_dir_all(&user_data_dir).unwrap();
    let stdin_path = root.path().join("session-start-stdin.json");
    let marker_path = root.path().join("session-start-count");
    let additional_context = "SessionStart context from the fixture";
    let output = serde_json::json!({
        "hookSpecificOutput": {
            "hookEventName": "SessionStart",
            "additionalContext": additional_context,
        }
    })
    .to_string();
    let command = format!(
        "cat > '{}'; printf x >> '{}'; printf '%s' '{}'",
        stdin_path.display(),
        marker_path.display(),
        output
    );
    let config = serde_json::json!({
        "hooks": {
            "SessionStart": [{
                "matcher": "startup",
                "hooks": [{"type": "command", "command": command}]
            }]
        }
    });
    write_hook_config(&user_data_dir, &config);

    let requests = Arc::new(Mutex::new(Vec::new()));
    let adapter = Arc::new(PromptCaptureProvider {
        requests: requests.clone(),
    });
    let runtime =
        test_runtime_with_hooks(root.path(), &project_root, &user_data_dir, adapter.clone()).await;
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
            "Use startup context",
            Some(32),
        ))
        .await
        .unwrap();

    let input: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&stdin_path).unwrap()).unwrap();
    assert_eq!(input["session_id"], run.to_string());
    assert_eq!(input["cwd"], project_root.to_string_lossy().as_ref());
    assert_eq!(input["hook_event_name"], "SessionStart");
    assert_eq!(std::fs::read_to_string(&marker_path).unwrap(), "x");
    assert!(requests.lock().unwrap().iter().any(|request| {
        request.iter().any(|message| {
            message.role() == Role::System
                && message.content().iter().any(|block| {
                    matches!(block, ContentBlock::Text { text } if text.contains(additional_context))
                })
        })
    }));
    let transcript = runtime.load_transcript_history(run).await.unwrap();
    assert!(
        transcript
            .iter()
            .flat_map(hull_core::Message::content)
            .any(|block| {
                matches!(block, ContentBlock::ToolCall(call)
                if call.name() == "hull_hook.SessionStart"
                    && call.arguments().as_object().is_some_and(|arguments| {
                        let keys = ["event", "source", "order", "effect_id", "arguments_hash"];
                        arguments.len() == keys.len()
                            && keys.iter().all(|key| arguments.contains_key(*key))
                            && arguments["event"] == "SessionStart"
                            && !arguments.contains_key("source_prefix_hash")
                    }))
            })
    );
    assert!(transcript.iter().any(|message| {
        message.content().iter().any(|block| {
            matches!(block, ContentBlock::Text { text } if text.starts_with("hull_hook.SessionStartComplete:"))
        })
    }));
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    drop(runtime);

    let restarted =
        test_runtime_with_hooks(root.path(), &project_root, &user_data_dir, adapter).await;
    assert_eq!(
        std::fs::read_to_string(&marker_path).unwrap(),
        "x",
        "opening a Runtime must not replay an already recorded hook"
    );
    restarted.shutdown(ShutdownMode::Drain).await.unwrap();
}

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
async fn pre_tool_use_transform_reaches_file_write_after_schema_and_path_checks() {
    let root = tempfile::tempdir().unwrap();
    let initial = serde_json::json!({
        "path": "original.txt",
        "content": "original",
        "expected_hash": null
    });
    let transformed = serde_json::json!({
        "hookSpecificOutput": {
            "hookEventName": "PreToolUse",
            "updatedInput": {
                "path": "rewritten.txt",
                "content": "rewritten by hook",
                "expected_hash": null
            }
        }
    })
    .to_string()
    .replace('\'', "'\\''");
    let command = format!("cat >/dev/null; printf '%s' '{transformed}'");
    let (runtime, _project, run, project_root, submission) =
        Box::pin(run_hooked_project_write(root.path(), initial, &command)).await;
    assert!(
        submission.is_ok(),
        "safe transformed input should dispatch: {submission:?}"
    );
    assert_eq!(
        fs::read_to_string(project_root.join("rewritten.txt")).unwrap(),
        "rewritten by hook"
    );
    assert!(!project_root.join("original.txt").exists());
    let transcript = runtime.load_transcript_history(run).await.unwrap();
    assert!(transcript.iter().any(|message| {
        message.content().iter().any(|block| {
            matches!(block, ContentBlock::ToolResult(result)
                if matches!(result.outcome(), ToolOutcome::Success { .. }))
        })
    }));
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn pre_tool_use_rejects_invalid_transforms_and_returns_veto_as_tool_error() {
    let initial = serde_json::json!({
        "path": "original.txt",
        "content": "original",
        "expected_hash": null
    });
    let root = tempfile::tempdir().unwrap();
    let invalid = serde_json::json!({
        "hookSpecificOutput": {
            "hookEventName": "PreToolUse",
            "updatedInput": {"path": "missing-content.txt"}
        }
    })
    .to_string()
    .replace('\'', "'\\''");
    let command = format!("cat >/dev/null; printf '%s' '{invalid}'");
    let (runtime, _project, run, project_root, submission) = Box::pin(run_hooked_project_write(
        root.path(),
        initial.clone(),
        &command,
    ))
    .await;
    assert!(
        submission.is_ok(),
        "schema rejection should be returned as a tool result: {submission:?}"
    );
    let transcript = runtime.load_transcript_history(run).await.unwrap();
    assert!(transcript.iter().any(|message| {
        message.content().iter().any(|block| {
            matches!(block, ContentBlock::ToolResult(result)
                if matches!(result.outcome(), ToolOutcome::Error { code, .. } if code == "invalid_hook_input"))
        })
    }));
    assert!(!project_root.join("missing-content.txt").exists());
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();

    let root = tempfile::tempdir().unwrap();
    let denied = serde_json::json!({
        "hookSpecificOutput": {
            "hookEventName": "PreToolUse",
            "permissionDecision": "deny",
            "permissionDecisionReason": "File write denied by hook",
            "updatedInput": {
                "path": "must-not-be-written.txt",
                "content": "deny wins over replacement input",
                "expected_hash": null
            }
        }
    })
    .to_string()
    .replace('\'', "'\\''");
    let command = format!("cat >/dev/null; printf '%s' '{denied}'");
    let (runtime, project, run, project_root, submission) = Box::pin(run_hooked_project_write(
        root.path(),
        initial.clone(),
        &command,
    ))
    .await;
    assert!(
        submission.is_ok(),
        "veto should be returned as a tool result: {submission:?}"
    );
    let transcript = runtime.load_transcript_history(run).await.unwrap();
    let denied_call = transcript
        .iter()
        .flat_map(hull_core::Message::content)
        .find_map(|block| match block {
            ContentBlock::ToolResult(result)
                if matches!(result.outcome(), ToolOutcome::Denied { .. }) =>
            {
                assert!(result.effect_id().is_none());
                Some(result.call_id())
            }
            _ => None,
        })
        .expect("PreToolUse veto result is present");
    let events = runtime
        .events_after(project, EventCursor::ZERO)
        .await
        .unwrap()
        .events;
    assert!(events.iter().any(|event| matches!(
        event.event,
        hull_core::DomainEvent::ToolCallNotDispatched {
            call,
            outcome: hull_core::ToolCallNoDispatchOutcome::Denied,
            ..
        } if call == denied_call
    )));
    assert!(!events.iter().any(|event| matches!(
        event.event,
        hull_core::DomainEvent::EffectIntent { call, .. } if call == denied_call
    )));
    assert!(!project_root.join("original.txt").exists());
    assert!(!project_root.join("must-not-be-written.txt").exists());
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn pre_tool_use_transform_cannot_escape_project_root() {
    let root = tempfile::tempdir().unwrap();
    let initial = serde_json::json!({
        "path": "original.txt",
        "content": "original",
        "expected_hash": null
    });
    let traversal = serde_json::json!({
        "hookSpecificOutput": {
            "hookEventName": "PreToolUse",
            "updatedInput": {
                "path": "../outside-from-hook.txt",
                "content": "must stay inside the project",
                "expected_hash": null
            }
        }
    })
    .to_string()
    .replace('\'', "'\\''");
    let command = format!("cat >/dev/null; printf '%s' '{traversal}'");
    let (runtime, project, run, project_root, submission) =
        Box::pin(run_hooked_project_write(root.path(), initial, &command)).await;
    assert!(
        submission.is_ok(),
        "invalid transformed arguments are returned as a tool error"
    );
    let transcript = runtime.load_transcript_history(run).await.unwrap();
    assert!(transcript.iter().any(|message| {
        message.content().iter().any(|block| {
            matches!(block, ContentBlock::ToolResult(result)
                if matches!(result.outcome(), ToolOutcome::Error { code, .. } if code == "invalid_tool_arguments"))
        })
    }));
    assert!(
        !project_root
            .parent()
            .unwrap()
            .join("outside-from-hook.txt")
            .exists()
    );
    let events = runtime
        .events_after(project, EventCursor::ZERO)
        .await
        .unwrap()
        .events;
    assert!(!events.iter().any(|event| matches!(
        event.event,
        hull_core::DomainEvent::EffectIntent {
            run: event_run,
            tool_name: ref name,
            ..
        } if event_run == run && name == "project.write_file"
    )));
    assert!(
        !events
            .iter()
            .any(|event| matches!(event.event, hull_core::DomainEvent::FileWriteIntent { .. }))
    );
    assert!(!events.iter().any(|event| matches!(
        event.event,
        hull_core::DomainEvent::FileWriteSettled { run: event_run, .. } if event_run == run
    )));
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
