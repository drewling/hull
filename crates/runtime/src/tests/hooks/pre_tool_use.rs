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
