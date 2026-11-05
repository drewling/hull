use super::*;
use std::{
    fs,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::Duration,
};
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
    let calls = Arc::new(AtomicUsize::new(0));
    let saw_tool_result = Arc::new(AtomicBool::new(false));
    let arguments = serde_json::json!({
        "path": "durable.txt",
        "content": "written before the hook failed",
        "expected_hash": null
    });
    let runtime = test_runtime_with_hooks_and_tools(
        root.path(),
        &project_root,
        &user_data_dir,
        Arc::new(ConfigurableToolProvider {
            calls: calls.clone(),
            saw_tool_result: saw_tool_result.clone(),
            tool_name: "project.write_file",
            fragment: serde_json::to_string(&arguments).unwrap(),
            arguments,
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

    runtime
        .submit(generate_command(
            CommandId::new(),
            run,
            AttemptId::new(),
            task,
            Scope::new(project, None, None).unwrap(),
            seat,
            MessageId::new(),
            "Write the file",
            Some(64),
        ))
        .await
        .unwrap();

    assert_eq!(calls.load(Ordering::SeqCst), 2);
    assert!(saw_tool_result.load(Ordering::SeqCst));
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

    let Err(RuntimeError::HookFailed(detail)) = result else {
        panic!("expected timed-out UserPromptSubmit hook failure");
    };
    assert!(detail.contains("UserPromptSubmit hook 'sleep 3' timed out after 1s"));
    assert!(detail.contains("provider was not dispatched"));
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
#[allow(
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
    let provider_calls = Arc::new(AtomicUsize::new(0));
    let project = ProjectId::new();
    let runtime = test_runtime_with_hooks_and_tools(
        root.path(),
        &project_root,
        &user_data_dir,
        Arc::new(ConfigurableToolProvider {
            calls: provider_calls.clone(),
            saw_tool_result: Arc::new(AtomicBool::new(false)),
            tool_name: "project.write_file",
            arguments: arguments.clone(),
            fragment: serde_json::to_string(&arguments).unwrap(),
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

    assert_eq!(provider_calls.load(Ordering::SeqCst), 1);
    assert!(!project_root.join("must-not-be-written.txt").exists());
    let events = runtime
        .events_after(project, EventCursor::ZERO)
        .await
        .unwrap()
        .events;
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
    assert!(result.effect_id().is_none());

    assert!(events.iter().any(|event| matches!(
        event.event,
        hull_core::DomainEvent::ToolCallNotDispatched {
            call,
            outcome: hull_core::ToolCallNoDispatchOutcome::Cancelled,
            ..
        } if call == cancelled_call
    )));
    assert!(!events.iter().any(|event| matches!(
        event.event,
        hull_core::DomainEvent::EffectIntent { call, .. } if call == cancelled_call
    )));
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

struct TwoWriteProvider {
    calls: Arc<AtomicUsize>,
}

impl Provider for TwoWriteProvider {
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
        Box::pin(async move {
            if invocation >= 2 {
                return Ok(Box::pin(stream::iter(vec![
                    Ok(ProviderEvent::TextDelta("both writes are done".into())),
                    Ok(ProviderEvent::Completed),
                ])) as ProviderStream);
            }
            let arguments = serde_json::json!({
                "path": format!("event-{invocation}.txt"),
                "content": format!("write {invocation}"),
                "expected_hash": null
            });
            let provider_call_id =
                ProviderCallId::new(format!("config-event-{invocation}")).unwrap();
            let Some(tool_name) = request
                .tools()
                .iter()
                .find(|tool| tool.name == "project.write_file")
                .map(|tool| tool.name.clone())
            else {
                return Err(ProviderError::Transient);
            };
            let fragment = serde_json::to_string(&arguments).unwrap();
            Ok(Box::pin(stream::iter(vec![
                Ok(ProviderEvent::ToolCallStarted {
                    index: 0,
                    provider_call_id: provider_call_id.clone(),
                    name: tool_name.clone(),
                }),
                Ok(ProviderEvent::ToolCallArgumentsDelta { index: 0, fragment }),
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

fn shell_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

#[tokio::test]
async fn hook_config_changes_take_effect_on_the_next_event_not_mid_event() {
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("project");
    let user_data_dir = root.path().join("user-data");
    fs::create_dir_all(&project_root).unwrap();
    fs::create_dir_all(&user_data_dir).unwrap();
    let replacement = serde_json::json!({
        "hooks": {
            "PostToolUse": [{
                "matcher": "project.write_file",
                "hooks": [{
                    "type": "command",
                    "command": "cat >/dev/null; printf new >> next-event.log"
                }]
            }]
        }
    })
    .to_string();
    let replace_config = format!(
        "cat >/dev/null; printf '%s' {} > hooks.json; printf x >> old-first.log",
        shell_quote(&replacement)
    );
    write_hook_config(
        &project_root,
        &serde_json::json!({
            "hooks": {
                "PostToolUse": [{
                    "matcher": "project.write_file",
                    "hooks": [
                        {"type": "command", "command": replace_config},
                        {"type": "command", "command": "cat >/dev/null; printf x >> old-second.log"}
                    ]
                }]
            }
        }),
    );
    let project = ProjectId::new();
    let provider_calls = Arc::new(AtomicUsize::new(0));
    let runtime = test_runtime_with_hooks_and_tools(
        root.path(),
        &project_root,
        &user_data_dir,
        Arc::new(TwoWriteProvider {
            calls: provider_calls.clone(),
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

    runtime
        .submit(generate_command(
            CommandId::new(),
            run,
            AttemptId::new(),
            task,
            Scope::new(project, None, None).unwrap(),
            seat,
            MessageId::new(),
            "Make two writes",
            Some(64),
        ))
        .await
        .unwrap();

    assert_eq!(provider_calls.load(Ordering::SeqCst), 3);
    assert_eq!(
        fs::read_to_string(project_root.join("old-first.log")).unwrap(),
        "x"
    );
    assert_eq!(
        fs::read_to_string(project_root.join("old-second.log")).unwrap(),
        "x"
    );
    assert_eq!(
        fs::read_to_string(project_root.join("next-event.log")).unwrap(),
        "new"
    );
    assert!(project_root.join("event-0.txt").exists());
    assert!(project_root.join("event-1.txt").exists());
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
                tool_name: "project.write_file",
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
    runtime
        .set_seat_turn_limit(seat, SeatTurnLimit::Limited(1))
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
            "Stop at the configured turn limit",
            Some(32),
        ))
        .await
        .unwrap();

    assert_eq!(provider_calls.load(Ordering::SeqCst), 1);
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

#[tokio::test]
async fn terminal_harness_shutdown_does_not_admit_a_stop_continuation() {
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
                    "Stop when the harness shuts down",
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
    .expect("Stop hook should be active before harness shutdown");

    let report = runtime.shutdown(ShutdownMode::CancelActive).await.unwrap();
    let result = generation.await.unwrap();

    assert_eq!(report.cancelled, 1);
    assert!(
        result.is_err(),
        "shutdown should cancel the active generation"
    );
    assert_eq!(provider_calls.load(Ordering::SeqCst), 1);
}
