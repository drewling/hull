use super::*;
use std::{fs, sync::Arc, time::Duration};
use tokio::{io::AsyncReadExt, time::timeout};

async fn wait_for_hook_readiness(listener: &tokio::net::TcpListener, message: &str) {
    let (mut connection, _) = timeout(Duration::from_secs(30), listener.accept())
        .await
        .expect(message)
        .unwrap();
    let mut signal = [0; 1];
    timeout(Duration::from_secs(30), connection.read_exact(&mut signal))
        .await
        .expect(message)
        .unwrap();
    assert_eq!(signal, [b'x']);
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
async fn hook_context_never_exposes_sensitive_values_to_provider_or_transcript() {
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("project");
    let user_data_dir = root.path().join("user-data");
    fs::create_dir_all(&project_root).unwrap();
    fs::create_dir_all(&user_data_dir).unwrap();
    let start = r#"printf '%s' '{"hookSpecificOutput":{"hookEventName":"SessionStart","additionalContext":"safe start\nCookie:\nfixture-session-value"}}'"#;
    let prompt = r#"printf '%s' '{"hookSpecificOutput":{"hookEventName":"UserPromptSubmit","additionalContext":"safe prompt\nCredential:\nfixture-prompt-value"}}'"#;
    write_hook_config(
        &user_data_dir,
        &serde_json::json!({"hooks":{
            "SessionStart":[{"hooks":[{"type":"command","command":start}]}],
            "UserPromptSubmit":[{"hooks":[{"type":"command","command":prompt}]}]
        }}),
    );
    let provider = Arc::new(ScriptedProvider::new(vec![text_turn("done")]));
    let runtime =
        test_runtime_with_hooks(root.path(), &project_root, &user_data_dir, provider.clone()).await;
    let (project, seat, task, run) = (ProjectId::new(), SeatId::new(), TaskId::new(), RunId::new());
    create_project_and_task(&runtime, project, seat, task).await;
    generate_command(
        &runtime,
        CommandId::new(),
        run,
        task,
        Scope::of_project(project),
        seat,
        MessageId::new(),
        "use hook context",
        Some(64),
    )
    .await
    .unwrap();
    let transcript = runtime.load_transcript_history(run).await.unwrap();
    let provider_text = provider.requests(|requests| hook_transcript_text(&requests[0].messages));
    let persisted = hook_transcript_text(&transcript);
    assert!(
        persisted
            .find("Context from UserPromptSubmit hooks:")
            .unwrap()
            < persisted.find("UserPromptSubmit: accepted").unwrap()
    );
    for text in [&provider_text, &persisted] {
        assert!(text.contains("[redacted sensitive hook context]"));
        assert!(!text.contains("fixture-session-value") && !text.contains("fixture-prompt-value"));
    }
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn prompt_veto_hides_multiline_credentials_but_keeps_safe_reasons() {
    for (reason, expected) in [
        (
            "Cookie:\nfixture-veto-value",
            "[redacted sensitive hook output]",
        ),
        (
            "Please add a project summary",
            "Please add a project summary",
        ),
    ] {
        let root = tempfile::tempdir().unwrap();
        let project_root = root.path().join("project");
        let user_data_dir = root.path().join("user-data");
        fs::create_dir_all(&project_root).unwrap();
        fs::create_dir_all(&user_data_dir).unwrap();
        let output = serde_json::json!({"decision":"block", "reason": reason}).to_string();
        let command = format!("printf '%s' '{output}'");
        write_hook_config(
            &user_data_dir,
            &serde_json::json!({"hooks":{
                "UserPromptSubmit":[{"hooks":[{"type":"command","command":command}]}]
            }}),
        );
        let provider = Arc::new(ScriptedProvider::new(vec![text_turn("must not run")]));
        let runtime =
            test_runtime_with_hooks(root.path(), &project_root, &user_data_dir, provider.clone())
                .await;
        let (project, seat, task, run) =
            (ProjectId::new(), SeatId::new(), TaskId::new(), RunId::new());
        create_project_and_task(&runtime, project, seat, task).await;
        generate_command(
            &runtime,
            CommandId::new(),
            run,
            task,
            Scope::of_project(project),
            seat,
            MessageId::new(),
            "submit prompt",
            Some(64),
        )
        .await
        .unwrap();
        let transcript = runtime.load_transcript_history(run).await.unwrap();
        let text = hook_transcript_text(&transcript);
        assert!(text.contains(expected));
        assert!(!text.contains("fixture-veto-value"));
        assert_eq!(provider.request_count(), 0);
        runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    }
}

#[tokio::test]
async fn failing_hook_never_exposes_command_or_stderr_credentials() {
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("project");
    let user_data_dir = root.path().join("user-data");
    fs::create_dir_all(&project_root).unwrap();
    fs::create_dir_all(&user_data_dir).unwrap();
    write_hook_config(
        &user_data_dir,
        &serde_json::json!({"hooks":{
            "UserPromptSubmit":[{"hooks":[{"type":"command","command":"printf 'Cookie: fixture-cookie-value' >&2; exit 9"}]}]
        }}),
    );
    let provider = Arc::new(ScriptedProvider::new(vec![text_turn("must not run")]));
    let runtime =
        test_runtime_with_hooks(root.path(), &project_root, &user_data_dir, provider.clone()).await;
    let (project, seat, task, run) = (ProjectId::new(), SeatId::new(), TaskId::new(), RunId::new());
    create_project_and_task(&runtime, project, seat, task).await;
    let error = generate_command(
        &runtime,
        CommandId::new(),
        run,
        task,
        Scope::of_project(project),
        seat,
        MessageId::new(),
        "fail safely",
        Some(64),
    )
    .await
    .unwrap_err();
    let transcript = runtime.load_transcript_history(run).await.unwrap();
    assert!(!error.to_string().contains("fixture-cookie-value"));
    assert!(!hook_transcript_text(&transcript).contains("fixture-cookie-value"));
    assert_eq!(provider.request_count(), 0);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn cancelling_prompt_hook_cancels_the_run_without_provider_dispatch() {
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("project");
    let user_data_dir = root.path().join("user-data");
    fs::create_dir_all(&project_root).unwrap();
    fs::create_dir_all(&user_data_dir).unwrap();
    let started = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = started.local_addr().unwrap().port();
    let command =
        format!("cat >/dev/null; printf x | /usr/bin/nc -w 1 127.0.0.1 {port}; exec /bin/sleep 30");
    write_hook_config(
        &user_data_dir,
        &serde_json::json!({"hooks":{
            "UserPromptSubmit":[{"hooks":[{"type":"command","command":command}]}]
        }}),
    );
    let provider = Arc::new(ScriptedProvider::new(vec![text_turn("must not run")]));
    let runtime =
        test_runtime_with_hooks(root.path(), &project_root, &user_data_dir, provider.clone()).await;
    let (project, seat, task, run) = (ProjectId::new(), SeatId::new(), TaskId::new(), RunId::new());
    create_project_and_task(&runtime, project, seat, task).await;
    let generation = {
        let runtime = runtime.clone();
        tokio::spawn(async move {
            generate_command(
                &runtime,
                CommandId::new(),
                run,
                task,
                Scope::of_project(project),
                seat,
                MessageId::new(),
                "cancel prompt hook",
                Some(64),
            )
            .await
        })
    };
    wait_for_hook_readiness(&started, "Prompt hook should start before cancellation").await;
    runtime.cancel(CommandId::new(), run).await.unwrap();
    assert!(matches!(
        generation.await.unwrap(),
        Err(RuntimeError::Provider(ProviderError::Cancelled))
    ));
    assert_eq!(
        runtime
            .run_record(Some(project), run)
            .await
            .unwrap()
            .unwrap()
            .state,
        RunState::Cancelled
    );
    assert_eq!(provider.request_count(), 0);
    let transcript = runtime.load_transcript_history(run).await.unwrap();
    assert!(!hook_transcript_text(&transcript).contains("UserPromptSubmit: failed"));
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "Exercise hook side effects across the public interrupted-run retry lifecycle."
)]
async fn retrying_a_stopped_run_does_not_replay_user_prompt_hooks() {
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("project");
    let user_data_dir = root.path().join("user-data");
    fs::create_dir_all(&project_root).unwrap();
    fs::create_dir_all(&user_data_dir).unwrap();
    let marker = root.path().join("prompt-hook-runs");
    let command = format!(
        "printf x >> '{}'; printf '%s' '{{\"hookSpecificOutput\":{{\"hookEventName\":\"UserPromptSubmit\",\"additionalContext\":\"retained guidance\"}}}}'",
        marker.display()
    );
    write_hook_config(
        &user_data_dir,
        &serde_json::json!({"hooks":{
            "UserPromptSubmit":[{"hooks":[{"type":"command","command":command}]}]
        }}),
    );
    let provider = Arc::new(ScriptedProvider::new(vec![
        tool_turn("list", "project.list_dir", serde_json::json!({"path":"."})),
        text_turn("turn limit reached"),
        text_turn("continued"),
    ]));
    let project = ProjectId::new();
    let runtime = test_runtime_with_hooks_and_tools(
        root.path(),
        &project_root,
        &user_data_dir,
        provider.clone(),
        vec![ToolRegistration::project_list_dir(
            project,
            project_root.clone(),
        )],
    )
    .await;
    let (seat, task, run) = (SeatId::new(), TaskId::new(), RunId::new());
    create_project_and_task(&runtime, project, seat, task).await;
    runtime
        .set_seat_turn_limit(seat, SeatTurnLimit::Limited(1))
        .await
        .unwrap();
    let prompt = Message::new(
        MessageId::new(),
        Role::User,
        vec![ContentBlock::Text {
            text: "list files".into(),
        }],
    );
    let result = runtime
        .generate(
            CommandId::new(),
            seat,
            crate::SeatMessageExecution {
                run,
                work: Some((Scope::of_project(project), task)),
                route: RouteId::from("scripted-route"),
                max_output_tokens: Some(64),
            },
            vec![prompt.clone()],
            None,
        )
        .await;
    assert!(matches!(result, Err(RuntimeError::ToolRoundLimit)));
    assert_eq!(fs::read_to_string(&marker).unwrap(), "x");
    let decision = DecisionId::from_uuid(uuid::Uuid::new_v5(
        &run.as_uuid(),
        &AttemptId::FIRST.get().to_be_bytes(),
    ));
    let pin = runtime
        .interrupted_run_for_decision(project, decision)
        .await
        .unwrap()
        .unwrap();
    runtime
        .retry_stopped_decision(crate::RetryStoppedDecision {
            command_id: CommandId::new(),
            project,
            pin,
            messages: vec![prompt],
            max_output_tokens: Some(64),
            effort: None,
        })
        .await
        .unwrap();
    assert_eq!(fs::read_to_string(&marker).unwrap(), "x");
    assert_eq!(provider.request_count(), 3);
    assert!(provider.requests(|requests| {
        hook_transcript_text(&requests[2].messages).contains("retained guidance")
    }));
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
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
    generate_command(
        &runtime,
        CommandId::new(),
        run,
        task,
        Scope::of_project(project),
        seat,
        MessageId::new(),
        "Read the hook context",
        Some(64),
    )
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
    let completion = text.find("SessionStart: completed (2 handler(s))").unwrap();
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

    generate_command(
        &runtime,
        CommandId::new(),
        run,
        task,
        Scope::new(project, None, None).unwrap(),
        seat,
        MessageId::new(),
        "Write the file",
        Some(64),
    )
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

    let result = generate_command(
        &runtime,
        CommandId::new(),
        run,
        task,
        Scope::new(project, None, None).unwrap(),
        seat,
        MessageId::new(),
        "Do not dispatch after hook timeout",
        Some(32),
    )
    .await;

    let Err(RuntimeError::HookFailed(detail)) = result else {
        panic!("expected timed-out UserPromptSubmit hook failure");
    };
    assert!(detail.contains("UserPromptSubmit hook timed out after 1s"));
    assert!(detail.contains("provider was not dispatched"));
    assert_eq!(provider.request_count(), 0);
    let transcript = runtime.load_transcript_history(run).await.unwrap();
    assert!(transcript.iter().any(|message| {
        message.role() == Role::HookNote
            && message.content().iter().any(|block| {
                matches!(block, ContentBlock::Text { text }
                    if text.contains("UserPromptSubmit hook") && text.contains("timed out after 1s"))
            })
    }));
    assert!(hook_transcript_text(&transcript).contains("UserPromptSubmit: failed"));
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
    let started = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = started.local_addr().unwrap().port();
    let command =
        format!("cat >/dev/null; printf x | /usr/bin/nc -w 1 127.0.0.1 {port}; exec /bin/sleep 30");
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
            generate_command(
                &runtime,
                CommandId::new(),
                run,
                task,
                Scope::new(project, None, None).unwrap(),
                seat,
                MessageId::new(),
                "Cancel while PreToolUse is running",
                Some(64),
            )
            .await
        })
    };
    wait_for_hook_readiness(&started, "PreToolUse hook should start before cancellation").await;
    runtime.cancel(CommandId::new(), run).await.unwrap();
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

    generate_command(
        &runtime,
        CommandId::new(),
        run,
        task,
        Scope::new(project, None, None).unwrap(),
        seat,
        MessageId::new(),
        "Stop at the configured turn limit",
        Some(32),
    )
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
    let started = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = started.local_addr().unwrap().port();
    let command = format!(
        "cat >/dev/null; printf started > '{}'; printf x | /usr/bin/nc -w 1 127.0.0.1 {port}; sleep 30; printf '%s' '{{\"hookSpecificOutput\":{{\"hookEventName\":\"Stop\",\"decision\":\"continue\",\"reason\":\"Finish the acceptance test.\"}}}}'; printf finished >> '{}'",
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
            generate_command(
                &runtime,
                CommandId::new(),
                run,
                task,
                Scope::new(project, None, None).unwrap(),
                seat,
                MessageId::new(),
                "Cancel the pending Stop continuation",
                Some(64),
            )
            .await
        })
    };
    wait_for_hook_readiness(&started, "Stop hook should start before cancellation").await;
    runtime.cancel(CommandId::new(), run).await.unwrap();
    let result = generation.await.unwrap();

    assert!(result.is_err());
    assert_eq!(provider.request_count(), 1);
    assert_eq!(fs::read_to_string(marker).unwrap(), "started");
    let transcript = runtime.load_transcript_history(run).await.unwrap();
    assert!(transcript.iter().any(|message| {
        message.role() == Role::HookNote
            && message.content().iter().any(|block| {
                matches!(block, ContentBlock::Text { text }
                    if text.starts_with("Stop:") && text.contains("cancelled"))
            })
    }));
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
