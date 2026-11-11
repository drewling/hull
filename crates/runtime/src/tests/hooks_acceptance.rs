use super::*;
use std::{fs, sync::Arc, time::Duration};
use tokio::time::{sleep, timeout};

fn hook_transcript_text(messages: &[Message]) -> String {
    messages
        .iter()
        .flat_map(Message::content)
        .filter_map(|block| match block {
            ContentBlock::Text { text } => Some(text.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[tokio::test]
async fn session_start_preserves_context_diagnostics_and_matching_handler_count() {
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("project");
    let user_data_dir = root.path().join("user-data");
    fs::create_dir_all(&project_root).unwrap();
    write_hook_config(
        &project_root,
        &serde_json::json!({
            "hooks": { "SessionStart": [
                { "matcher": "resume", "hooks": [{ "type": "command", "command": "printf skipped" }] },
                { "matcher": "startup", "hooks": [{ "type": "command", "command":
                    "printf '%s' '{\"hookSpecificOutput\":{\"hookEventName\":\"SessionStart\",\"additionalContext\":\"first context\"}}'"
                }] },
                { "hooks": [{ "type": "command", "command": "printf not-json" }] }
            ] }
        }),
    );
    let provider = Arc::new(ScriptedProvider::new(vec![text_turn("done")]));
    let runtime = test_runtime_with_hooks_and_tools(
        root.path(),
        &project_root,
        &user_data_dir,
        provider.clone(),
        Vec::new(),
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
            task,
            Scope::of_project(project),
            seat,
            MessageId::new(),
            "Read the hook context",
            Some(64),
        ))
        .await
        .unwrap();
    let transcript = runtime.load_transcript_history(run).await.unwrap();
    let text = hook_transcript_text(&transcript);
    let context = text
        .find("Context from SessionStart hooks:\nfirst context")
        .unwrap();
    let diagnostic = text
        .find("SessionStart hook output from project hooks.json:")
        .unwrap();
    let completion = text
        .find("hull_hook.SessionStartComplete: 2 handler(s)")
        .unwrap();
    assert!(context < diagnostic && diagnostic < completion, "{text}");
    assert_eq!(provider.request_count(), 1);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn post_tool_use_failure_keeps_the_written_file_and_recorded_result() {
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("project");
    let user_data_dir = root.path().join("user-data");
    fs::create_dir_all(&project_root).unwrap();
    fs::create_dir_all(&user_data_dir).unwrap();
    write_hook_config(
        &project_root,
        &serde_json::json!({
            "hooks": {
                "PostToolUse": [{
                    "matcher": "project.write_file",
                    "hooks": [{"type": "command", "command": "exit 9"}]
                }]
            }
        }),
    );

    let project = ProjectId::new();
    let arguments = serde_json::json!({
        "path": "durable.txt",
        "content": "written before the hook failed",
        "expected_hash": null
    });
    let provider = tool_then_done("project.write_file", arguments);
    let runtime = test_runtime_with_hooks_and_tools(
        root.path(),
        &project_root,
        &user_data_dir,
        provider.clone(),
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

    runtime
        .submit(generate_command(
            CommandId::new(),
            run,
            task,
            Scope::new(project, None, None).unwrap(),
            seat,
            MessageId::new(),
            "Write the file",
            Some(64),
        ))
        .await
        .unwrap();

    assert_eq!(provider.request_count(), 2);
    assert!(provider.requests(|requests| has_tool_result(&requests[1])));
    assert_eq!(
        fs::read_to_string(project_root.join("durable.txt")).unwrap(),
        "written before the hook failed"
    );
    let transcript = runtime.load_transcript_history(run).await.unwrap();
    assert!(transcript.iter().any(|message| {
        message.content().iter().any(|block| {
            matches!(block, ContentBlock::ToolResult(result)
                if matches!(result.outcome(), ToolOutcome::Success { .. }))
        })
    }));
    assert!(hook_transcript_text(&transcript).contains("Hook diagnostic from project hooks.json"));
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn timed_out_prompt_hook_is_recorded_and_prevents_provider_dispatch() {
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
                    "hooks": [{"type": "command", "command": "printf 'partial output'; sleep 3", "timeout": 1}]
                }]
            }
        }),
    );
    let provider = Arc::new(ScriptedProvider::new(vec![text_turn("command accepted")]));
    let runtime =
        test_runtime_with_hooks(root.path(), &project_root, &user_data_dir, provider.clone()).await;
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let run = RunId::new();
    create_project_and_task(&runtime, project, seat, task).await;

    let result = runtime
        .submit(generate_command(
            CommandId::new(),
            run,
            task,
            Scope::new(project, None, None).unwrap(),
            seat,
            MessageId::new(),
            "Do not dispatch after hook timeout",
            Some(32),
        ))
        .await;

    let Err(RuntimeError::HookFailed(detail)) = result else {
        panic!("expected timed-out UserPromptSubmit hook failure");
    };
    assert!(
        detail.contains(
            "UserPromptSubmit hook 'printf 'partial output'; sleep 3' timed out after 1s"
        )
    );
    assert!(detail.contains("provider was not dispatched"));
    assert_eq!(provider.request_count(), 0);
    let transcript = runtime.load_transcript_history(run).await.unwrap();
    assert!(transcript.iter().any(|message| {
        message.content().iter().any(|block| {
            matches!(block, ContentBlock::ToolResult(result)
                if matches!(result.outcome(), ToolOutcome::Error { code, .. } if code == "process_timeout"))
        })
    }));
    assert!(
        hook_transcript_text(&transcript).contains("hull_hook.UserPromptSubmitComplete: failed")
    );
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "Keep cancellation, paired-result, and no-effect checks in one end-to-end regression."
)]
async fn cancelling_pre_tool_use_hook_pairs_outer_call_with_cancelled_result() {
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("project");
    let user_data_dir = root.path().join("user-data");
    fs::create_dir_all(&project_root).unwrap();
    fs::create_dir_all(&user_data_dir).unwrap();
    let marker = root.path().join("pre-tool-use-hook-started");
    let command = format!("cat >/dev/null; touch '{}'; sleep 30", marker.display());
    write_hook_config(
        &user_data_dir,
        &serde_json::json!({
            "hooks": {
                "PreToolUse": [{
                    "matcher": "project.write_file",
                    "hooks": [{"type": "command", "command": command}]
                }]
            }
        }),
    );

    let arguments = serde_json::json!({
        "path": "must-not-be-written.txt",
        "content": "cancel before dispatch",
        "expected_hash": null
    });
    let provider = tool_then_done("project.write_file", arguments);
    let project = ProjectId::new();
    let runtime = test_runtime_with_hooks_and_tools(
        root.path(),
        &project_root,
        &user_data_dir,
        provider.clone(),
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

    let generation = {
        let runtime = runtime.clone();
        tokio::spawn(async move {
            runtime
                .submit(generate_command(
                    CommandId::new(),
                    run,
                    task,
                    Scope::new(project, None, None).unwrap(),
                    seat,
                    MessageId::new(),
                    "Cancel while PreToolUse is running",
                    Some(64),
                ))
                .await
        })
    };
    timeout(Duration::from_secs(5), async {
        while !marker.exists() {
            sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("PreToolUse hook should start before cancellation");
    runtime
        .submit(RuntimeCommand::Cancel {
            command_id: CommandId::new(),
            run,
        })
        .await
        .unwrap();
    assert!(generation.await.unwrap().is_err());

    assert_eq!(provider.request_count(), 1);
    assert!(!project_root.join("must-not-be-written.txt").exists());
    let transcript = runtime.load_transcript_history(run).await.unwrap();
    let cancelled_call = transcript
        .iter()
        .flat_map(Message::content)
        .find_map(|block| match block {
            ContentBlock::ToolCall(call) if call.name() == "project.write_file" => Some(call.id()),
            _ => None,
        })
        .expect("the provider's write-file call should remain in the transcript");
    let result = transcript
        .iter()
        .flat_map(Message::content)
        .find_map(|block| match block {
            ContentBlock::ToolResult(result) if result.call_id() == cancelled_call => Some(result),
            _ => None,
        })
        .expect("the cancelled tool call should have a paired result");
    assert!(matches!(result.outcome(), ToolOutcome::Cancelled));

    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn stop_continuation_respects_the_terminal_unattended_turn_limit() {
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("project");
    let user_data_dir = root.path().join("user-data");
    fs::create_dir_all(&project_root).unwrap();
    fs::create_dir_all(&user_data_dir).unwrap();
    write_hook_config(
        &project_root,
        &serde_json::json!({
            "hooks": {
                "Stop": [{
                    "hooks": [{
                        "type": "command",
                        "command": "cat >/dev/null; printf '%s' '{\"hookSpecificOutput\":{\"hookEventName\":\"Stop\",\"decision\":\"continue\",\"reason\":\"Finish the acceptance test.\"}}'"
                    }]
                }]
            }
        }),
    );
    let provider = Arc::new(ScriptedProvider::new(vec![
        text_turn("Initial answer"),
        text_turn("Finished after the requested check"),
    ]));
    let runtime =
        test_runtime_with_hooks(root.path(), &project_root, &user_data_dir, provider.clone()).await;
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let run = RunId::new();
    create_project_and_task(&runtime, project, seat, task).await;
    runtime
        .set_seat_turn_limit(seat, SeatTurnLimit::Limited(1))
        .await
        .unwrap();

    runtime
        .submit(generate_command(
            CommandId::new(),
            run,
            task,
            Scope::new(project, None, None).unwrap(),
            seat,
            MessageId::new(),
            "Stop at the configured turn limit",
            Some(32),
        ))
        .await
        .unwrap();

    assert_eq!(provider.request_count(), 1);
    let transcript = runtime.load_transcript_history(run).await.unwrap();
    assert!(hook_transcript_text(&transcript).contains("continuation was not admitted"));
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn stop_continuation_is_not_admitted_after_cancellation_during_the_hook() {
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("project");
    let user_data_dir = root.path().join("user-data");
    fs::create_dir_all(&project_root).unwrap();
    fs::create_dir_all(&user_data_dir).unwrap();
    let marker = root.path().join("stop-hook-started");
    let command = format!(
        "cat >/dev/null; printf started > '{}'; sleep 30; printf '%s' '{{\"hookSpecificOutput\":{{\"hookEventName\":\"Stop\",\"decision\":\"continue\",\"reason\":\"Finish the acceptance test.\"}}}}'; printf finished >> '{}'",
        marker.display(),
        marker.display()
    );
    write_hook_config(
        &project_root,
        &serde_json::json!({"hooks":{"Stop":[{"hooks":[{"type":"command","command":command}]}]}}),
    );
    let provider = Arc::new(ScriptedProvider::new(vec![
        text_turn("Initial answer"),
        text_turn("Finished after the requested check"),
    ]));
    let runtime =
        test_runtime_with_hooks(root.path(), &project_root, &user_data_dir, provider.clone()).await;
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let run = RunId::new();
    create_project_and_task(&runtime, project, seat, task).await;
    let generation = {
        let runtime = runtime.clone();
        tokio::spawn(async move {
            runtime
                .submit(generate_command(
                    CommandId::new(),
                    run,
                    task,
                    Scope::new(project, None, None).unwrap(),
                    seat,
                    MessageId::new(),
                    "Cancel the pending Stop continuation",
                    Some(64),
                ))
                .await
        })
    };
    timeout(Duration::from_secs(5), async {
        while !marker.exists() {
            sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("Stop hook should start before cancellation");
    runtime
        .submit(RuntimeCommand::Cancel {
            command_id: CommandId::new(),
            run,
        })
        .await
        .unwrap();
    let result = generation.await.unwrap();

    assert!(result.is_err());
    assert_eq!(provider.request_count(), 1);
    assert_eq!(fs::read_to_string(marker).unwrap(), "started");
    let transcript = runtime.load_transcript_history(run).await.unwrap();
    assert!(transcript.iter().any(|message| {
        message.content().iter().any(|block| {
            matches!(block, ContentBlock::ToolResult(result)
                if matches!(result.outcome(), ToolOutcome::Cancelled))
        })
    }));
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
