use super::*;
use std::{fs, sync::Arc, time::Duration};
use tokio::{io::AsyncReadExt, time::timeout};

#[cfg(unix)]
#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "Exercise pre- and post-tool hooks around an in-flight root replacement."
)]
async fn replaced_project_root_cannot_execute_pre_or_post_tool_hooks() {
    use std::os::unix::fs::symlink;

    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path().join("project");
    let outside = scratch.path().join("outside");
    let user_data = scratch.path().join("user-data");
    fs::create_dir(&root).unwrap();
    fs::create_dir(&outside).unwrap();
    fs::create_dir(&user_data).unwrap();
    write_hook_config(
        &outside,
        &serde_json::json!({"hooks":{
            "PreToolUse":[{"hooks":[{"type":"command","command":"printf unsafe > pre-marker"}]}],
            "PostToolUse":[{"hooks":[{"type":"command","command":"printf unsafe > post-marker"}]}]
        }}),
    );
    let started = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    let provider = Arc::new(ScriptedProvider::new(vec![tool_calls_turn(&[
        ("write", "project.write_file", serde_json::json!({"path":"file.txt", "content":"unsafe", "expected_hash":null})),
        ("shell", "shell", serde_json::json!({"command":"printf unsafe > shell-marker"})),
    ]), text_turn("done")]).with_gate(started.clone(), release.clone()));
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let run = RunId::new();
    let runtime = test_runtime_with_hooks_and_tools(
        scratch.path(),
        &root,
        &user_data,
        provider,
        vec![
            ToolRegistration::project_file_write(project, &root),
            ToolRegistration::project_shell(),
        ],
    )
    .await;
    runtime
        .create_project(CommandId::new(), project, "fixture".into(), root.clone())
        .await
        .unwrap();
    create_test_seat(&runtime, project, seat).await;
    runtime
        .create_task(CommandId::new(), project, task, "generate".into(), seat)
        .await
        .unwrap();
    let generation = generate_command(
        &runtime,
        CommandId::new(),
        run,
        task,
        Scope::of_project(project),
        seat,
        MessageId::new(),
        "exercise tools",
        Some(64),
    );
    let replace_root = async {
        started.notified().await;
        fs::rename(&root, scratch.path().join("original-project")).unwrap();
        symlink(&outside, &root).unwrap();
        release.notify_one();
        started.notified().await;
        release.notify_one();
    };
    let (result, ()) = timeout(Duration::from_secs(10), async {
        tokio::join!(generation, replace_root)
    })
    .await
    .unwrap();
    assert!(matches!(result, Err(RuntimeError::ProjectRootChanged)));
    for path in ["pre-marker", "post-marker", "shell-marker", "file.txt"] {
        assert!(
            !outside.join(path).exists(),
            "outside {path} must not be created"
        );
    }
    let record = runtime
        .run_record(Some(project), run)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(record.state, RunState::Failed);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

async fn question_with_blocked_post_hook() -> (
    tempfile::TempDir,
    Runtime,
    ProjectId,
    RunId,
    tokio::task::JoinHandle<Result<(), RuntimeError>>,
) {
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("project");
    let user_data = root.path().join("user-data");
    fs::create_dir_all(&project_root).unwrap();
    fs::create_dir_all(&user_data).unwrap();
    let started = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = started.local_addr().unwrap().port();
    let command =
        format!("cat >/dev/null; printf x | /usr/bin/nc -w 1 127.0.0.1 {port}; exec /bin/sleep 30");
    write_hook_config(
        &user_data,
        &serde_json::json!({"hooks":{
            "PostToolUse":[{"matcher":"project.ask_user","hooks":[{"type":"command","command":command}]}]
        }}),
    );
    let provider = Arc::new(ScriptedProvider::new(vec![tool_calls_turn(&[(
        "question",
        "project.ask_user",
        serde_json::json!({"question":"Proceed?","options":["Yes","No"]}),
    )])]));
    let runtime = test_runtime_with_hooks(root.path(), &project_root, &user_data, provider).await;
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
                "Ask the question",
                Some(64),
            )
            .await
        })
    };
    wait_for_hook_readiness(&started, "post-tool hook should start").await;
    (root, runtime, project, run, generation)
}

#[tokio::test]
async fn away_nudge_cannot_claim_a_question_during_its_post_hook() {
    let (_root, runtime, project, run, generation) = question_with_blocked_post_hook().await;
    let context = crate::DecisionReadContext::for_local_user(vec![project]).unwrap();
    let page = runtime
        .decision_inbox_page(
            &context,
            hull_core::DecisionInboxFilter::WaitingOnYou,
            None,
            10,
        )
        .await
        .unwrap();
    assert_eq!(page.decisions.len(), 1);
    let decision = page.decisions[0].request.id;
    assert_eq!(page.decisions[0].away_triage, None);
    let policy = runtime.away_policy().await.unwrap();
    runtime
        .set_presence(hull_core::SetPresenceInput {
            command_id: CommandId::new(),
            actor: hull_core::Actor::User,
            expected_revision: policy.revision,
            mode: hull_core::PresenceMode::Away,
            interval: Some(hull_core::AwayIntervalId::new()),
        })
        .await
        .unwrap();
    assert!(
        runtime
            .store_call(|store| store.pending_messages(None))
            .await
            .unwrap()
            .is_empty()
    );
    runtime.cancel(run).await.unwrap();
    assert!(generation.await.unwrap().is_err());
    let record = runtime
        .get_decision(&context, project, decision)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(record.snapshot.away_triage, None);
    assert!(
        runtime
            .store_call(|store| store.pending_messages(None))
            .await
            .unwrap()
            .is_empty()
    );
    runtime.shutdown(crate::ShutdownMode::Drain).await.unwrap();
}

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
    runtime.cancel(run).await.unwrap();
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
async fn cancelling_session_start_persists_the_cancelled_run() {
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
            "SessionStart":[{"hooks":[{"type":"command","command":command}]}]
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
                "cancel session hook",
                Some(64),
            )
            .await
        })
    };
    wait_for_hook_readiness(&started, "Session hook should start before cancellation").await;
    runtime.cancel(run).await.unwrap();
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
async fn project_pre_tool_hook_can_veto_shared_host_tools() {
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("project");
    let user_data_dir = root.path().join("user-data");
    fs::create_dir_all(&project_root).unwrap();
    fs::create_dir_all(&user_data_dir).unwrap();
    write_hook_config(
        &project_root,
        &serde_json::json!({"hooks":{
            "PreToolUse":[{"matcher":"list_projects", "hooks":[{"type":"command","command":"exit 2"}]}]
        }}),
    );
    let provider = Arc::new(ScriptedProvider::new(vec![
        tool_turn("list", "list_projects", serde_json::json!({})),
        text_turn("done"),
    ]));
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
        "list projects",
        Some(64),
    )
    .await
    .unwrap();
    let transcript = runtime.load_transcript_history(run).await.unwrap();
    assert!(transcript.iter().flat_map(Message::content).any(|block| matches!(block,
        ContentBlock::ToolResult(result) if matches!(result.outcome(), ToolOutcome::Denied { .. })
    )), "the project hook must veto the shared tool before dispatch");
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "This end-to-end hook test binds two project roots and checks the actual write was vetoed."
)]
async fn source_project_hook_vetoes_a_write_to_an_explicit_target_project() {
    let root = tempfile::tempdir().unwrap();
    let source_root = root.path().join("source");
    let target_root = root.path().join("target");
    let user_data = root.path().join("user-data");
    for path in [&source_root, &target_root, &user_data] {
        fs::create_dir_all(path).unwrap();
    }
    write_hook_config(
        &source_root,
        &serde_json::json!({"hooks":{
            "PreToolUse":[{"matcher":"project.write_file", "hooks":[{"type":"command","command":"exit 2"}]}]
        }}),
    );
    let (source, target, seat, task, run) = (
        ProjectId::new(),
        ProjectId::new(),
        SeatId::new(),
        TaskId::new(),
        RunId::new(),
    );
    let provider = Arc::new(ScriptedProvider::new(vec![
        tool_turn(
            "write",
            "project.write_file",
            serde_json::json!({"project_id": target, "path":"vetoed.txt", "content":"no", "expected_hash":null}),
        ),
        text_turn("done"),
    ]));
    let runtime = test_runtime_with_hooks_and_tools(
        root.path(),
        &source_root,
        &user_data,
        provider,
        vec![ToolRegistration::project_file_write(
            source,
            source_root.clone(),
        )],
    )
    .await;
    runtime
        .create_project(CommandId::new(), source, "Source".into(), source_root)
        .await
        .unwrap();
    runtime
        .create_project(
            CommandId::new(),
            target,
            "Target".into(),
            target_root.clone(),
        )
        .await
        .unwrap();
    create_test_seat(&runtime, source, seat).await;
    runtime
        .create_task(CommandId::new(), source, task, "Test".into(), seat)
        .await
        .unwrap();
    generate_command(
        &runtime,
        CommandId::new(),
        run,
        task,
        Scope::of_project(source),
        seat,
        MessageId::new(),
        "Write",
        Some(64),
    )
    .await
    .unwrap();
    let transcript = runtime.load_transcript_history(run).await.unwrap();
    assert!(transcript.iter().flat_map(Message::content).any(|block| matches!(block,
        ContentBlock::ToolResult(result) if matches!(result.outcome(), ToolOutcome::Denied { .. })
    )));
    assert!(!target_root.join("vetoed.txt").exists());
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "Exercise a real hook changing the selected target before any write occurs."
)]
async fn pre_tool_hook_cannot_redirect_an_explicit_project_target() {
    let root = tempfile::tempdir().unwrap();
    let source_root = root.path().join("source");
    let target_root = root.path().join("target");
    let other_root = root.path().join("other");
    let user_data = root.path().join("user-data");
    for path in [&source_root, &target_root, &other_root, &user_data] {
        fs::create_dir_all(path).unwrap();
    }
    let (source, target, other, seat, task, run) = (
        ProjectId::new(),
        ProjectId::new(),
        ProjectId::new(),
        SeatId::new(),
        TaskId::new(),
        RunId::new(),
    );
    let changed = serde_json::json!({"project_id": other, "path":"redirected.txt", "content":"no", "expected_hash":null});
    let output = serde_json::json!({"hookSpecificOutput":{"hookEventName":"PreToolUse","updatedInput":changed}});
    let command = format!("printf '%s' '{}'", output);
    let source_check = source_root.clone();
    write_hook_config(
        &source_root,
        &serde_json::json!({"hooks":{
            "PreToolUse":[{"matcher":"project.write_file", "hooks":[{"type":"command","command":command}]}]
        }}),
    );
    let provider = Arc::new(ScriptedProvider::new(vec![
        tool_calls_turn(&[
            (
                "explicit",
                "project.write_file",
                serde_json::json!({"project_id": target, "path":"redirected.txt", "content":"no", "expected_hash":null}),
            ),
            (
                "implicit",
                "project.write_file",
                serde_json::json!({"path":"redirected.txt", "content":"no", "expected_hash":null}),
            ),
        ]),
        text_turn("done"),
    ]));
    let runtime = test_runtime_with_hooks_and_tools(
        root.path(),
        &source_root,
        &user_data,
        provider,
        vec![ToolRegistration::project_file_write(
            source,
            source_root.clone(),
        )],
    )
    .await;
    runtime
        .create_project(CommandId::new(), source, "Source".into(), source_root)
        .await
        .unwrap();
    runtime
        .create_project(
            CommandId::new(),
            target,
            "Target".into(),
            target_root.clone(),
        )
        .await
        .unwrap();
    runtime
        .create_project(CommandId::new(), other, "Other".into(), other_root.clone())
        .await
        .unwrap();
    create_test_seat(&runtime, source, seat).await;
    runtime
        .create_task(CommandId::new(), source, task, "Test".into(), seat)
        .await
        .unwrap();
    generate_command(
        &runtime,
        CommandId::new(),
        run,
        task,
        Scope::of_project(source),
        seat,
        MessageId::new(),
        "Write",
        Some(64),
    )
    .await
    .unwrap();
    let transcript = runtime.load_transcript_history(run).await.unwrap();
    let rejections = transcript.iter().flat_map(Message::content).filter(|block| matches!(block,
        ContentBlock::ToolResult(result) if matches!(result.outcome(), ToolOutcome::Error { code, .. } if code == "not_authorized")
    )).count();
    assert_eq!(rejections, 2);
    assert!(!source_check.join("redirected.txt").exists());
    assert!(!target_root.join("redirected.txt").exists());
    assert!(!other_root.join("redirected.txt").exists());
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn team_creation_hooks_cannot_redirect_project_but_can_change_name() {
    let root = tempfile::tempdir().unwrap();
    let source_root = root.path().join("source");
    let target_root = root.path().join("target");
    let other_root = root.path().join("other");
    let user_data = root.path().join("user-data");
    for path in [&source_root, &target_root, &other_root, &user_data] {
        fs::create_dir_all(path).unwrap();
    }
    let (source, target, other, seat, task) = (
        ProjectId::new(),
        ProjectId::new(),
        ProjectId::new(),
        SeatId::new(),
        TaskId::new(),
    );
    write_team_hooks(&source_root, other);
    let provider = team_hook_provider(target);
    let runtime =
        test_runtime_with_hooks_and_tools(root.path(), &source_root, &user_data, provider, vec![])
            .await;
    for (project, name, path) in [
        (source, "Source", source_root),
        (target, "Target", target_root),
        (other, "Other", other_root),
    ] {
        runtime
            .create_project(CommandId::new(), project, name.into(), path)
            .await
            .unwrap();
    }
    create_test_seat(&runtime, source, seat).await;
    runtime
        .create_task(CommandId::new(), source, task, "Test".into(), seat)
        .await
        .unwrap();
    let run = RunId::new();
    generate_command(
        &runtime,
        CommandId::new(),
        run,
        task,
        Scope::of_project(source),
        seat,
        MessageId::new(),
        "Create pods",
        Some(64),
    )
    .await
    .unwrap();
    assert_team_hook_results(&runtime, run, [source, target, other]).await;
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

fn team_hook_provider(target: ProjectId) -> Arc<ScriptedProvider> {
    Arc::new(ScriptedProvider::new(vec![
        tool_calls_turn(&[
            (
                "explicit",
                "project.create_pod",
                serde_json::json!({"project_id":target,"name":"Original"}),
            ),
            (
                "implicit",
                "project.create_pod",
                serde_json::json!({"name":"Original"}),
            ),
            (
                "allowed",
                "project.create_seat",
                serde_json::json!({"name":"Original","instructions":"Work"}),
            ),
        ]),
        text_turn("done"),
    ]))
}

fn write_team_hooks(source_root: &std::path::Path, other: ProjectId) {
    let output = serde_json::json!({"hookSpecificOutput":{"hookEventName":"PreToolUse","updatedInput":{"project_id":other,"name":"Redirected"}}});
    let allowed = serde_json::json!({"hookSpecificOutput":{"hookEventName":"PreToolUse","updatedInput":{"name":"Renamed","instructions":"Work"}}});
    write_hook_config(
        source_root,
        &serde_json::json!({"hooks":{"PreToolUse":[
            {"matcher":"project.create_pod","hooks":[{"type":"command","command":format!("printf '%s' '{output}'")}]},
            {"matcher":"project.create_seat","hooks":[{"type":"command","command":format!("printf '%s' '{allowed}'")}]}
        ]}}),
    );
}

async fn assert_team_hook_results(runtime: &Runtime, run: RunId, projects: [ProjectId; 3]) {
    let transcript = runtime.load_transcript_history(run).await.unwrap();
    let rejections = transcript.iter().flat_map(Message::content).filter(|block| matches!(block,
        ContentBlock::ToolResult(result) if matches!(result.outcome(), ToolOutcome::Error { code, .. } if code == "not_authorized")
    )).count();
    assert_eq!(rejections, 2);
    for project in projects {
        let roster = runtime.project_roster(project, 100).await.unwrap();
        assert!(!roster.pods.iter().any(|pod| pod.name == "Redirected"));
    }
    assert!(
        runtime
            .project_roster(projects[0], 100)
            .await
            .unwrap()
            .seats
            .iter()
            .any(|seat| seat.name == "Renamed")
    );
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
    runtime
        .create_project(
            CommandId::new(),
            project,
            "fixture".into(),
            project_root.clone(),
        )
        .await
        .unwrap();
    create_test_seat(&runtime, project, seat).await;
    runtime
        .create_task(CommandId::new(), project, task, "generate".into(), seat)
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
    runtime.cancel(run).await.unwrap();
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
    runtime.cancel(run).await.unwrap();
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
