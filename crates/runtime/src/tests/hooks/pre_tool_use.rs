use super::*;

struct RetryingReadProvider {
    calls: Arc<AtomicUsize>,
    config_path: PathBuf,
    retry_configuration: String,
}

impl Provider for RetryingReadProvider {
    fn capabilities(&self, _route: &Route) -> CapabilityAvailability {
        [Capability::Streaming, Capability::ToolCalls]
            .into_iter()
            .collect()
    }

    fn stream(
        &self,
        request: ProviderRequest,
        _cancellation: CancellationToken,
    ) -> ProviderFuture<'_, Result<ProviderStream, ProviderError>> {
        let invocation = self.calls.fetch_add(1, Ordering::SeqCst);
        if invocation == 1 && fs::write(&self.config_path, &self.retry_configuration).is_err() {
            return Box::pin(async { Err(ProviderError::Transient) });
        }
        Box::pin(async move {
            if invocation >= 4 {
                return Ok(Box::pin(stream::iter(vec![
                    Ok(ProviderEvent::TextDelta("blocked safely".into())),
                    Ok(ProviderEvent::Completed),
                ])) as ProviderStream);
            }
            let arguments = serde_json::json!({
                "path": if invocation < 2 { "first.txt" } else { "different.txt" }
            });
            let provider_call_id = ProviderCallId::new(format!("pre-tool-retry-{invocation}"))
                .map_err(|_| ProviderError::Transient)?;
            let Some(tool_name) = request
                .tools()
                .iter()
                .find(|tool| tool.name == "project.read_file")
                .map(|tool| tool.name.clone())
            else {
                return Err(ProviderError::Transient);
            };
            Ok(Box::pin(stream::iter(vec![
                Ok(ProviderEvent::ToolCallStarted {
                    index: 0,
                    provider_call_id: provider_call_id.clone(),
                    name: tool_name.clone(),
                }),
                Ok(ProviderEvent::ToolCallArgumentsDelta {
                    index: 0,
                    fragment: serde_json::to_string(&arguments)
                        .map_err(|_| ProviderError::Transient)?,
                }),
                Ok(ProviderEvent::ToolCallComplete {
                    index: 0,
                    provider_call_id,
                    name: tool_name,
                    arguments,
                }),
                Ok(ProviderEvent::Completed),
            ])) as ProviderStream)
        })
    }
}

fn pre_tool_use_invocations(transcript: &[Message]) -> usize {
    transcript
        .iter()
        .flat_map(Message::content)
        .filter(|block| {
            matches!(block, ContentBlock::ToolCall(call) if call.name() == "hull_hook.PreToolUse")
        })
        .count()
}

fn timed_out_pre_tool_use_failures(transcript: &[Message]) -> Vec<String> {
    transcript
        .iter()
        .flat_map(Message::content)
        .filter_map(|block| match block {
            ContentBlock::ToolResult(result) => match result.outcome() {
                ToolOutcome::Error { code, message }
                    if code == "hook_failed" && message.contains("timed out after 1s") =>
                {
                    Some(message.clone())
                }
                _ => None,
            },
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn pre_tool_timeout_retry_suppresses_only_identical_request_and_config() {
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("project");
    let user_data_dir = root.path().join("user-data");
    fs::create_dir_all(&project_root).unwrap();
    fs::create_dir_all(&user_data_dir).unwrap();
    let marker = root.path().join("pre-tool-hook-runs");
    let escaped_marker = marker.display().to_string().replace('\'', "'\\''");
    let hook_config = |label| {
        serde_json::json!({
            "hooks": {
                "PreToolUse": [{
                    "matcher": "project.read_file",
                    "hooks": [{
                        "type": "command",
                        "command": format!(
                            "cat >/dev/null; printf {label} >> '{escaped_marker}'; printf 'partial output'; sleep 3"
                        ),
                        "timeout": 1
                    }]
                }]
            }
        })
    };
    write_hook_config(&user_data_dir, &hook_config('A'));
    let provider_calls = Arc::new(AtomicUsize::new(0));
    let retry_configuration = hook_config('B').to_string();
    let config_path = user_data_dir.join("hooks.json");
    let project = ProjectId::new();
    let runtime = test_runtime_with_hooks_and_tools(
        root.path(),
        &project_root,
        &user_data_dir,
        Arc::new(RetryingReadProvider {
            calls: provider_calls.clone(),
            config_path,
            retry_configuration,
        }),
        vec![ToolRegistration::project_file_read(
            project,
            project_root.clone(),
        )],
    )
    .await;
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
            "Read the requested files",
            Some(64),
        ))
        .await
        .unwrap();

    assert_eq!(provider_calls.load(Ordering::SeqCst), 5);
    assert_eq!(fs::read_to_string(&marker).unwrap(), "ABB");
    let transcript = runtime.load_transcript_history(run).await.unwrap();
    assert_eq!(
        pre_tool_use_invocations(&transcript),
        3,
        "a changed configuration and different input each run the hook, while the exact repeat is suppressed"
    );
    let messages = timed_out_pre_tool_use_failures(&transcript);
    assert_eq!(messages.len(), 4);
    assert!(
        messages
            .iter()
            .all(|message| message.ends_with("; tool was not dispatched"))
    );
    assert_ne!(messages[0], messages[1], "the changed hook config must run");
    assert_eq!(
        messages[2], messages[3],
        "an identical retry under unchanged config must receive the same blocked result"
    );
    assert!(messages[0].contains("timed out after 1s"));
    assert!(messages[3].contains("timed out after 1s"));
    let events = runtime
        .events_after(project, EventCursor::ZERO)
        .await
        .unwrap()
        .events;
    assert!(!events.iter().any(|event| matches!(
        &event.event,
        hull_core::DomainEvent::EffectIntent { run: event_run, tool_name, .. }
            if *event_run == run && tool_name == "project.read_file"
    )));
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

async fn run_hooked_project_write(
    root: &Path,
    initial_input: serde_json::Value,
    hook_command: &str,
) -> (
    Runtime,
    ProjectId,
    RunId,
    std::path::PathBuf,
    Result<(), RuntimeError>,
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
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
