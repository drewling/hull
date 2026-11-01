use super::*;
use std::{
    fs,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio::time::{sleep, timeout};

fn write_hook_config(path: &std::path::Path, config: &serde_json::Value) {
    fs::write(path.join("hooks.json"), serde_json::to_vec(config).unwrap()).unwrap();
}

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
                    "hooks": [{"type": "command", "command": "sleep 3", "timeout": 1}]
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
            "Do not dispatch after hook timeout",
            Some(32),
        ))
        .await;

    assert!(matches!(result, Err(RuntimeError::HookFailed)));
    assert!(requests.lock().unwrap().is_empty());
    let transcript = runtime.load_transcript_history(run).await.unwrap();
    assert!(transcript.iter().any(|message| {
        message.content().iter().any(|block| {
            matches!(block, ContentBlock::ToolResult(result)
                if matches!(result.outcome(), ToolOutcome::Unknown { .. }))
        })
    }));
    assert!(
        hook_transcript_text(&transcript).contains("hull_hook.UserPromptSubmitComplete: failed")
    );
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn cancelling_a_running_hook_stops_its_process_group_and_records_unknown() {
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("project");
    let user_data_dir = root.path().join("user-data");
    fs::create_dir_all(&project_root).unwrap();
    fs::create_dir_all(&user_data_dir).unwrap();
    let marker = root.path().join("hook-progress");
    let command = format!(
        "cat >/dev/null; printf started > '{}'; sleep 30; printf finished >> '{}'",
        marker.display(),
        marker.display()
    );
    write_hook_config(
        &user_data_dir,
        &serde_json::json!({
            "hooks": {
                "UserPromptSubmit": [{
                    "hooks": [{"type": "command", "command": command}]
                }]
            }
        }),
    );
    let requests = Arc::new(Mutex::new(Vec::new()));
    let runtime = test_runtime_with_hooks(
        root.path(),
        &project_root,
        &user_data_dir,
        Arc::new(PromptCaptureProvider { requests }),
    )
    .await;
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
                    AttemptId::new(),
                    task,
                    Scope::new(project, None, None).unwrap(),
                    seat,
                    MessageId::new(),
                    "Cancel during the hook",
                    Some(32),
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
    .expect("hook process should start before the cancellation deadline");
    runtime
        .submit(RuntimeCommand::Cancel {
            command_id: CommandId::new(),
            run,
        })
        .await
        .unwrap();
    let result = generation.await.unwrap();

    assert!(
        result.is_err(),
        "cancelled hook should not admit the prompt"
    );
    assert_eq!(fs::read_to_string(marker).unwrap(), "started");
    let transcript = runtime.load_transcript_history(run).await.unwrap();
    assert!(transcript.iter().any(|message| {
        message.content().iter().any(|block| {
            matches!(block, ContentBlock::ToolResult(result)
                if matches!(result.outcome(), ToolOutcome::Unknown { .. }))
        })
    }));
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}









#[tokio::test]
async fn settled_pre_post_and_stop_hooks_are_not_replayed_after_runtime_restart() {
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("project");
    let user_data_dir = root.path().join("user-data");
    fs::create_dir_all(&project_root).unwrap();
    fs::create_dir_all(&user_data_dir).unwrap();
    write_hook_config(
        &project_root,
        &serde_json::json!({
            "hooks": {
                "PreToolUse": [{
                    "matcher": "project.write_file",
                    "hooks": [{"type": "command", "command": "cat >/dev/null; printf x >> pre.count"}]
                }],
                "PostToolUse": [{
                    "matcher": "project.write_file",
                    "hooks": [{"type": "command", "command": "cat >/dev/null; printf x >> post.count"}]
                }],
                "Stop": [{
                    "hooks": [{"type": "command", "command": "cat >/dev/null; printf x >> stop.count"}]
                }]
            }
        }),
    );
    let project = ProjectId::new();
    let calls = Arc::new(AtomicUsize::new(0));
    let saw_tool_result = Arc::new(AtomicBool::new(false));
    let arguments = serde_json::json!({
        "path": "restart.txt",
        "content": "settled",
        "expected_hash": null
    });
    let attempt = AttemptId::new();
    let command_id = CommandId::new();
    let run = RunId::new();
    let task = TaskId::new();
    let seat = SeatId::new();
    let message_id = MessageId::new();
    let build_runtime = || {
        test_runtime_with_hooks_and_tools(
            root.path(),
            &project_root,
            &user_data_dir,
            Arc::new(ConfigurableToolProvider {
                calls: calls.clone(),
                saw_tool_result: saw_tool_result.clone(),
                fragment: serde_json::to_string(&arguments).unwrap(),
                arguments: arguments.clone(),
            }),
            vec![ToolRegistration::project_file_write(
                project,
                project_root.clone(),
            )],
        )
    };
    let runtime = build_runtime().await;
    create_project_and_task(&runtime, project, seat, task).await;
    let command = || {
        generate_command(
            command_id,
            run,
            attempt,
            task,
            Scope::new(project, None, None).unwrap(),
            seat,
            message_id,
            "Write once",
            Some(64),
        )
    };
    runtime.submit(command()).await.unwrap();
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    drop(runtime);

    let reopened = build_runtime().await;
    reopened.submit(command()).await.unwrap();

    assert_eq!(calls.load(Ordering::SeqCst), 2);
    for marker in ["pre.count", "post.count", "stop.count"] {
        assert_eq!(fs::read_to_string(project_root.join(marker)).unwrap(), "x");
    }
    reopened.shutdown(ShutdownMode::Drain).await.unwrap();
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
        "cat >/dev/null; touch '{}'; sleep 30; printf '%s' '{{\"hookSpecificOutput\":{{\"hookEventName\":\"Stop\",\"decision\":\"continue\",\"reason\":\"Finish the acceptance test.\"}}}}'",
        marker.display()
    );
    write_hook_config(
        &project_root,
        &serde_json::json!({"hooks":{"Stop":[{"hooks":[{"type":"command","command":command}]}]}}),
    );
    let provider_calls = Arc::new(AtomicUsize::new(0));
    let runtime = test_runtime_with_hooks(
        root.path(),
        &project_root,
        &user_data_dir,
        Arc::new(StopContinuationProvider {
            calls: provider_calls.clone(),
            saw_reason: Arc::new(AtomicBool::new(false)),
        }),
    )
    .await;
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
                    AttemptId::new(),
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
    assert_eq!(provider_calls.load(Ordering::SeqCst), 1);
    let transcript = runtime.load_transcript_history(run).await.unwrap();
    assert!(transcript.iter().any(|message| {
        message.content().iter().any(|block| {
            matches!(block, ContentBlock::ToolResult(result)
                if matches!(result.outcome(), ToolOutcome::Unknown { .. }))
        })
    }));
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}


