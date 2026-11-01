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
async fn session_start_hook_runs_once_redacts_context_and_hides_audit_records() {
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("workspace");
    let user_data_dir = root.path().join("user");
    std::fs::create_dir_all(&project_root).unwrap();
    std::fs::create_dir_all(&user_data_dir).unwrap();
    std::fs::write(
        project_root.join("hooks.json"),
        serde_json::to_vec(&serde_json::json!({
            "hooks": {
                "SessionStart": [{
                    "matcher": "startup",
                    "hooks": [{
                        "type": "command",
                        "command": "printf x >> .hook-count; printf '%s' '{\"hookSpecificOutput\":{\"hookEventName\":\"SessionStart\",\"additionalContext\":\"HOOK_SECRET_CONTEXT_MARKER\"}}'"
                    }]
                }]
            }
        }))
        .unwrap(),
    )
    .unwrap();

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
            RunId::new(),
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
    let requests = requests.lock().unwrap();
    assert!(requests[0].iter().any(|message| {
        message.role() == Role::System
            && message.content().iter().any(|block| {
                matches!(block, ContentBlock::Text { text } if text == "[redacted sensitive hook output]")
            })
    }));
    assert!(!requests[0].iter().any(|message| {
        message.content().iter().any(|block| {
            matches!(block, ContentBlock::Text { text } if text.contains("HOOK_SECRET_CONTEXT_MARKER"))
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
    std::fs::write(
        user_data_dir.join("hooks.json"),
        serde_json::to_vec(&config).unwrap(),
    )
    .unwrap();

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
async fn user_prompt_submit_exit_two_prevents_provider_dispatch() {
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("project");
    let user_data_dir = root.path().join("user-data");
    std::fs::create_dir_all(&project_root).unwrap();
    std::fs::create_dir_all(&user_data_dir).unwrap();
    let config = serde_json::json!({
        "hooks": {
            "UserPromptSubmit": [{
                "hooks": [{"type": "command", "command": "exit 2"}]
            }]
        }
    });
    std::fs::write(
        user_data_dir.join("hooks.json"),
        serde_json::to_vec(&config).unwrap(),
    )
    .unwrap();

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
    runtime
        .submit(generate_command(
            CommandId::new(),
            RunId::new(),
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
        "exit 2 from UserPromptSubmit must veto before the model provider is called"
    );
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
    fs::write(
        user_data_dir.join("hooks.json"),
        serde_json::to_vec(&config).unwrap(),
    )
    .unwrap();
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




