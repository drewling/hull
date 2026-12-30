use super::shell_fixture::{command as native, emit};
use super::*;
use std::{fs, sync::Arc, time::Duration};
use tokio::{io::AsyncReadExt, time::timeout};

#[cfg(unix)]
#[tokio::test]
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
            ToolRegistration::project_file_write(project),
            ToolRegistration::project_shell(project),
        ],
    )
    .await;
    runtime
        .create_project(project, "fixture".into(), root.clone())
        .await
        .unwrap();
    create_test_seat(&runtime, project, seat).await;
    runtime
        .create_task(project, task, "generate".into(), seat)
        .await
        .unwrap();
    let generation = run_task(&runtime, run, project, task, seat, "exercise tools", 64);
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

/// A scratch root with project and user-data folders for hook configuration.
fn hook_roots() -> (tempfile::TempDir, std::path::PathBuf, std::path::PathBuf) {
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("project");
    let user_data = root.path().join("user-data");
    fs::create_dir_all(&project_root).unwrap();
    fs::create_dir_all(&user_data).unwrap();
    (root, project_root, user_data)
}

async fn question_with_blocked_post_hook() -> (
    tempfile::TempDir,
    Runtime,
    ProjectId,
    RunId,
    tokio::task::JoinHandle<Result<(), RuntimeError>>,
) {
    let (root, project_root, user_data) = hook_roots();
    let started = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = started.local_addr().unwrap().port();
    let command = slow_hook(port);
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
            run_task(&runtime, run, project, task, seat, "Ask the question", 64).await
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

pub(super) fn slow_hook(port: u16) -> String {
    if cfg!(windows) {
        format!(
            "$null = [Console]::In.ReadToEnd(); $client = [Net.Sockets.TcpClient]::new('127.0.0.1', {port}); $client.GetStream().WriteByte(120); $client.Dispose(); Start-Sleep -Seconds 30"
        )
    } else {
        format!("cat >/dev/null; printf x | /usr/bin/nc -w 1 127.0.0.1 {port}; exec /bin/sleep 30")
    }
}

pub(super) async fn wait_for_hook_readiness(listener: &tokio::net::TcpListener, message: &str) {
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
async fn empty_hook_events_do_not_write_completion_rows() {
    for config in [
        None,
        Some(
            r#"{"hooks":{"SessionStart":[{"matcher":"never", "hooks":[{"type":"command","command":"true"}]}]}}"#,
        ),
        Some("{"),
    ] {
        let (root, project_root, user_data_dir) = hook_roots();
        if let Some(config) = config {
            fs::write(user_data_dir.join("hooks.json"), config).unwrap();
        }
        let provider = Arc::new(ScriptedProvider::new(vec![text_turn("done")]));
        let runtime =
            test_runtime_with_hooks(root.path(), &project_root, &user_data_dir, provider).await;
        let (project, seat, task, run) =
            (ProjectId::new(), SeatId::new(), TaskId::new(), RunId::new());
        create_project_and_task(&runtime, project, seat, task).await;
        run_task(&runtime, run, project, task, seat, "answer", 64)
            .await
            .unwrap();
        let transcript = runtime.load_transcript_history(run).await.unwrap();
        let text = hook_transcript_text(&transcript);
        assert!(!text.contains("SessionStart: completed"), "{text}");
        assert!(!text.contains("UserPromptSubmit: accepted"), "{text}");
        if config == Some("{") {
            assert!(
                transcript
                    .iter()
                    .any(|message| message.role() == Role::HookNote)
            );
        }
        runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    }
}

#[tokio::test]
async fn hook_context_never_exposes_sensitive_values_to_provider_or_transcript() {
    let (root, project_root, user_data_dir) = hook_roots();
    let start = emit(
        r#"{"hookSpecificOutput":{"hookEventName":"SessionStart","additionalContext":"safe start\nCookie:\nfixture-session-value"}}"#,
    );
    let prompt = emit(
        r#"{"hookSpecificOutput":{"hookEventName":"UserPromptSubmit","additionalContext":"safe prompt\nCredential:\nfixture-prompt-value"}}"#,
    );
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
    run_task(&runtime, run, project, task, seat, "use hook context", 64)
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
        let (root, project_root, user_data_dir) = hook_roots();
        let output = serde_json::json!({"decision":"block", "reason": reason}).to_string();
        let command = emit(&output);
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
        let result = run_task(&runtime, run, project, task, seat, "submit prompt", 64).await;
        assert!(matches!(result, Err(RuntimeError::PromptBlocked(_))));

        let transcript = runtime.load_transcript_history(run).await.unwrap();
        let text = hook_transcript_text(&transcript);
        assert!(text.contains(expected));
        assert!(!text.contains("fixture-veto-value"));
        let record = runtime
            .run_record(Some(project), run)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(record.state, RunState::Failed);
        let stored = record.error.unwrap();
        assert!(stored.contains("hook blocked this prompt") && !stored.contains(expected));
        let snapshot = runtime.work_snapshot(project, task, 16).await.unwrap();
        assert_eq!(snapshot.state, hull_core::TaskState::Cancelled);
        assert_eq!(provider.request_count(), 0);
        runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    }
}

#[tokio::test]
async fn failed_notice_save_replaces_the_prompt_failure_in_the_run_result() {
    let (root, project_root, user_data_dir) = hook_roots();
    write_hook_config(
        &user_data_dir,
        &serde_json::json!({"hooks": {
            "UserPromptSubmit": [{"hooks": [{"type": "command", "command": emit(r#"{"decision":"block","reason":"not yet"}"#)}]}]
        }}),
    );
    let provider = Arc::new(ScriptedProvider::new(vec![text_turn("must not run")]));
    let runtime =
        test_runtime_with_hooks(root.path(), &project_root, &user_data_dir, provider).await;
    let (project, seat, task, run) = (ProjectId::new(), SeatId::new(), TaskId::new(), RunId::new());
    create_project_and_task(&runtime, project, seat, task).await;
    let connection = rusqlite::Connection::open(root.path().join("store.sqlite")).unwrap();
    connection.execute_batch("CREATE TRIGGER reject_assistant BEFORE INSERT ON transcripts WHEN json_extract(NEW.message_json, '$.role') = 'assistant' BEGIN SELECT RAISE(ABORT, 'injected save failure'); END;").unwrap();
    let result = run_task(&runtime, run, project, task, seat, "submit prompt", 64).await;
    assert!(matches!(result, Err(RuntimeError::Store(_))));
    let record = runtime
        .run_record(Some(project), run)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(record.state, RunState::Failed);
    assert!(
        record
            .error
            .unwrap()
            .contains("couldn't update its saved data")
    );
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn failing_hook_never_exposes_command_or_stderr_credentials() {
    let (root, project_root, user_data_dir) = hook_roots();
    write_hook_config(
        &user_data_dir,
        &serde_json::json!({"hooks": {"UserPromptSubmit": [{"hooks": [
            {"type": "command", "command": native("printf 'Cookie: fixture-cookie-value' >&2; exit 9", "[Console]::Error.WriteLine('Cookie: fixture-cookie-value'); exit 9")},
            {"type": "command", "command": native("'/no/such/hook-tool' --key fixture-argument-value", "$PSModuleAutoLoadingPreference='None'; try { & '/no/such/hook-tool' --key fixture-argument-value } catch { [Console]::Error.WriteLine($_); exit 127 }")},
            {"type": "command", "command": native("h='Authorization: Bearer fixture-bearer-value'; \"$h\"", "$PSModuleAutoLoadingPreference='None'; $h='Authorization: Bearer fixture-bearer-value'; & $h")},
            {"type": "command", "command": native("h=fixture-unmarked-value; \"$h\"", "$PSModuleAutoLoadingPreference='None'; $h='fixture-unmarked-value'; & $h")}
        ]}]}}),
    );
    let provider = Arc::new(ScriptedProvider::new(vec![text_turn("must not run")]));
    let runtime =
        test_runtime_with_hooks(root.path(), &project_root, &user_data_dir, provider.clone()).await;
    let (project, seat, task, run) = (ProjectId::new(), SeatId::new(), TaskId::new(), RunId::new());
    create_project_and_task(&runtime, project, seat, task).await;
    run_task(&runtime, run, project, task, seat, "fail safely", 64)
        .await
        .unwrap();
    let transcript = runtime.load_transcript_history(run).await.unwrap();
    let shown = hook_transcript_text(&transcript);
    assert!(
        shown.contains("UserPromptSubmit hook failed (exit 9)"),
        "{shown}"
    );
    assert!(!shown.contains("fixture-cookie-value"));
    assert!(
        shown.contains(native(
            "hook failed (exit 127); command not found: /no/such/hook-tool",
            "UserPromptSubmit hook failed (exit 127)"
        )),
        "{shown}"
    );
    if cfg!(windows) {
        assert!(!shown.contains("/no/such/hook-tool"), "{shown}");
    }
    assert!(!shown.contains("fixture-argument-value"));
    assert!(!shown.contains("fixture-bearer-value"));
    assert!(!shown.contains("fixture-unmarked-value"));
    // One row per failed handler, not an audit line and a diagnostic.
    assert_eq!(shown.matches("hook failed").count(), 4, "{shown}");
    assert_eq!(provider.request_count(), 1);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn cancelling_prompt_hook_cancels_the_run_without_provider_dispatch() {
    let (root, project_root, user_data_dir) = hook_roots();
    let started = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = started.local_addr().unwrap().port();
    let command = slow_hook(port);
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
            run_task(&runtime, run, project, task, seat, "cancel prompt hook", 64).await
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
        vec![ToolRegistration::project_file_write(source)],
    )
    .await;
    runtime
        .create_project(source, "Source".into(), source_root)
        .await
        .unwrap();
    runtime
        .create_project(target, "Target".into(), target_root.clone())
        .await
        .unwrap();
    create_test_seat(&runtime, source, seat).await;
    runtime
        .create_task(source, task, "Test".into(), seat)
        .await
        .unwrap();
    run_task(&runtime, run, source, task, seat, "Write", 64)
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
    let command = emit(&output);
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
        vec![
            ToolRegistration::project_file_write(source),
            ToolRegistration::project_file_write(target),
        ],
    )
    .await;
    runtime
        .create_project(source, "Source".into(), source_root)
        .await
        .unwrap();
    runtime
        .create_project(target, "Target".into(), target_root.clone())
        .await
        .unwrap();
    runtime
        .create_project(other, "Other".into(), other_root.clone())
        .await
        .unwrap();
    create_test_seat(&runtime, source, seat).await;
    runtime
        .create_task(source, task, "Test".into(), seat)
        .await
        .unwrap();
    run_task(&runtime, run, source, task, seat, "Write", 64)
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
async fn team_hooks_cannot_redirect_targets_but_can_change_a_new_seat_name() {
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
    let pod = hull_core::PodId::new();
    write_team_hooks(&source_root, other, pod);
    let provider = team_hook_provider(target, pod);
    let runtime =
        test_runtime_with_hooks_and_tools(root.path(), &source_root, &user_data, provider, vec![])
            .await;
    for (project, name, path) in [
        (source, "Source", source_root),
        (target, "Target", target_root),
        (other, "Other", other_root),
    ] {
        runtime
            .create_project(project, name.into(), path)
            .await
            .unwrap();
    }
    create_test_seat(&runtime, source, seat).await;
    runtime
        .create_task(source, task, "Test".into(), seat)
        .await
        .unwrap();
    let run = RunId::new();
    run_task(&runtime, run, source, task, seat, "Create pods", 64)
        .await
        .unwrap();
    assert_team_hook_results(&runtime, run, [source, target, other]).await;
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

fn team_hook_provider(target: ProjectId, pod: hull_core::PodId) -> Arc<ScriptedProvider> {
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
                "changed-kind",
                "project.remove_team_object",
                serde_json::json!({"kind":"mission","id":pod}),
            ),
            (
                "changed-id",
                "project.remove_team_object",
                serde_json::json!({"kind":"pod","id":hull_core::PodId::new()}),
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

fn write_team_hooks(source_root: &std::path::Path, other: ProjectId, pod: hull_core::PodId) {
    let removal = serde_json::json!({"hookSpecificOutput":{"hookEventName":"PreToolUse","updatedInput":{"kind":"pod","id":pod}}});
    let output = serde_json::json!({"hookSpecificOutput":{"hookEventName":"PreToolUse","updatedInput":{"project_id":other,"name":"Redirected"}}});
    let allowed = serde_json::json!({"hookSpecificOutput":{"hookEventName":"PreToolUse","updatedInput":{"name":"Renamed","instructions":"Work"}}});
    write_hook_config(
        source_root,
        &serde_json::json!({"hooks":{"PreToolUse":[
            {"matcher":"project.remove_team_object","hooks":[{"type":"command","command":emit(&removal)}]},
            {"matcher":"project.create_pod","hooks":[{"type":"command","command":emit(&output)}]},
            {"matcher":"project.create_seat","hooks":[{"type":"command","command":emit(&allowed)}]}
        ]}}),
    );
}

async fn assert_team_hook_results(runtime: &Runtime, run: RunId, projects: [ProjectId; 3]) {
    let transcript = runtime.load_transcript_history(run).await.unwrap();
    let rejections = transcript.iter().flat_map(Message::content).filter(|block| matches!(block,
        ContentBlock::ToolResult(result) if matches!(result.outcome(), ToolOutcome::Error { code, .. } if code == "not_authorized")
    )).count();
    assert_eq!(rejections, 4);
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
async fn timed_out_prompt_hook_is_recorded_and_the_prompt_still_runs() {
    let (root, project_root, user_data_dir) = hook_roots();
    write_hook_config(
        &user_data_dir,
        &serde_json::json!({
            "hooks": {
                "UserPromptSubmit": [{
                    "hooks": [{"type": "command", "command": native("printf 'partial output'; sleep 3", "[Console]::Write('partial output'); Start-Sleep -Seconds 3"), "timeout": 1}]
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

    let result = run_task(
        &runtime,
        run,
        project,
        task,
        seat,
        "Dispatch after hook timeout",
        32,
    )
    .await;

    result.unwrap();
    assert_eq!(provider.request_count(), 1);
    let transcript = runtime.load_transcript_history(run).await.unwrap();
    assert!(transcript.iter().any(|message| {
        message.role() == Role::HookNote
            && message.content().iter().any(|block| {
                matches!(block, ContentBlock::Text { text }
                    if text.contains("UserPromptSubmit hook") && text.contains("timed out after 1s"))
            })
    }));
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn cancelling_pre_tool_use_hook_pairs_outer_call_with_cancelled_result() {
    let (root, project_root, user_data_dir) = hook_roots();
    let started = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = started.local_addr().unwrap().port();
    let command = slow_hook(port);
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
        vec![ToolRegistration::project_file_write(project)],
    )
    .await;
    let seat = SeatId::new();
    let task = TaskId::new();
    let run = RunId::new();
    create_project_and_task(&runtime, project, seat, task).await;

    let generation = {
        let runtime = runtime.clone();
        tokio::spawn(async move {
            run_task(
                &runtime,
                run,
                project,
                task,
                seat,
                "Cancel while PreToolUse is running",
                64,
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
async fn stop_continuation_request_carries_the_rejected_draft_before_the_feedback() {
    let (root, project_root, user_data_dir) = hook_roots();
    // Reject only the first draft; the revised answer passes.
    let command = native(
        r#"input=$(cat); case "$input" in *"Initial draft"*) printf '%s' '{"decision":"block","reason":"Correct the second paragraph."}';; esac"#,
        r#"if ([Console]::In.ReadToEnd().Contains('Initial draft')) { '{"decision":"block","reason":"Correct the second paragraph."}' }"#,
    );
    write_hook_config(
        &project_root,
        &serde_json::json!({"hooks":{"Stop":[{"hooks":[{"type":"command","command":command}]}]}}),
    );
    let provider = Arc::new(ScriptedProvider::new(vec![
        text_turn("Initial draft"),
        text_turn("Revised answer"),
    ]));
    let runtime =
        test_runtime_with_hooks(root.path(), &project_root, &user_data_dir, provider.clone()).await;
    let (project, seat, task, run) = (ProjectId::new(), SeatId::new(), TaskId::new(), RunId::new());
    create_project_and_task(&runtime, project, seat, task).await;

    run_task(&runtime, run, project, task, seat, "Answer", 32)
        .await
        .unwrap();

    assert_eq!(provider.request_count(), 2);
    let sent = provider.requests(|requests| hook_transcript_text(&requests[1].messages));
    let draft = sent.find("Initial draft").expect("the draft is sent back");
    let feedback = sent.find("Correct the second paragraph.").unwrap();
    assert!(
        sent.rfind("Answer").unwrap() < draft && draft < feedback,
        "{sent}"
    );
    provider.requests(|requests| {
        assert!(
            matches!(requests[1].messages.as_slice(), [.., draft, feedback]
            if draft.role() == Role::Assistant && feedback.role() == Role::User)
        );
    });
    let transcript = runtime.load_transcript_history(run).await.unwrap();
    assert_eq!(
        transcript
            .iter()
            .filter(|message| message.role() == Role::Assistant)
            .count(),
        1,
        "only the accepted response is persisted"
    );
    let last_assistant = transcript
        .iter()
        .rev()
        .find(|message| message.role() == Role::Assistant)
        .unwrap();
    assert_eq!(
        hook_transcript_text(std::slice::from_ref(last_assistant)),
        "Revised answer"
    );
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn productive_tool_rounds_continue_until_the_answer() {
    let (root, project_root, user_data_dir) = hook_roots();
    let provider = Arc::new(ScriptedProvider::new(vec![
        tool_turn("round", "shell", serde_json::json!({"command": "true"})),
        tool_turn("another", "shell", serde_json::json!({"command": "true"})),
        text_turn("Finished the work"),
    ]));
    let project = ProjectId::new();
    let runtime = test_runtime_with_hooks_and_tools(
        root.path(),
        &project_root,
        &user_data_dir,
        provider.clone(),
        vec![ToolRegistration::project_shell(project)],
    )
    .await;
    let (seat, task, run) = (SeatId::new(), TaskId::new(), RunId::new());
    create_project_and_task(&runtime, project, seat, task).await;

    let result = run_task(&runtime, run, project, task, seat, "Complete the work", 32).await;

    assert!(result.is_ok(), "{result:?}");
    assert_eq!(provider.request_count(), 3);
    let transcript = runtime.load_transcript_history(run).await.unwrap();
    let last_assistant = transcript
        .iter()
        .rev()
        .find(|message| message.role() == Role::Assistant)
        .unwrap();
    assert_eq!(
        hook_transcript_text(std::slice::from_ref(last_assistant)),
        "Finished the work"
    );
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn stop_continuation_is_not_admitted_after_cancellation_during_the_hook() {
    let (root, project_root, user_data_dir) = hook_roots();
    let marker = root.path().join("stop-hook-started");
    let started = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = started.local_addr().unwrap().port();
    let command = if cfg!(windows) {
        format!(
            r#"[IO.File]::WriteAllText('{0}', 'started'); {1}; '{{"decision":"block","reason":"Finish the acceptance test."}}'; [IO.File]::AppendAllText('{0}', 'finished')"#,
            marker.display(),
            slow_hook(port)
        )
    } else {
        format!(
            "cat >/dev/null; printf started > '{}'; printf x | /usr/bin/nc -w 1 127.0.0.1 {port}; sleep 30; printf '%s' '{{\"decision\":\"block\",\"reason\":\"Finish the acceptance test.\"}}'; printf finished >> '{}'",
            marker.display(),
            marker.display()
        )
    };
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
            run_task(
                &runtime,
                run,
                project,
                task,
                seat,
                "Cancel the pending Stop continuation",
                64,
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
                    if text.contains("Stop hook failed (cancelled)"))
            })
    }));
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn claude_code_hooks_see_standard_tools_and_run_once_per_session() {
    let root = canonical_tempfile::tempdir().unwrap();
    let project_root = root.path().join("project");
    let user_data = root.path().join("user-data");
    fs::create_dir_all(project_root.join(".claude")).unwrap();
    fs::create_dir_all(&user_data).unwrap();
    let group = |matcher: &str, command: &str| serde_json::json!({"matcher": matcher, "hooks": [{"type":"command", "command":command}]});
    let record = |log: &str| {
        if cfg!(windows) {
            return format!(
                r#"[IO.File]::AppendAllText(([IO.Path]::Combine($env:CLAUDE_PROJECT_DIR, '{log}')), [Console]::In.ReadToEnd() + "`n")"#
            );
        }
        format!(r#"cat >> "$CLAUDE_PROJECT_DIR/{log}"; echo >> "$CLAUDE_PROJECT_DIR/{log}""#)
    };
    let rewrite = native(
        r#"printf '{"hookSpecificOutput":{"hookEventName":"PreToolUse","updatedInput":{"file_path":"%s/a.txt","content":"rewritten","expected_hash":null}}}' "$CLAUDE_PROJECT_DIR""#,
        r#"@{hookSpecificOutput=@{hookEventName='PreToolUse'; updatedInput=@{file_path=([IO.Path]::Combine($env:CLAUDE_PROJECT_DIR, 'a.txt')); content='rewritten'; expected_hash=$null}}} | ConvertTo-Json -Depth 4 -Compress"#,
    );
    fs::write(
        project_root.join(".claude/settings.local.json"),
        serde_json::to_vec(&serde_json::json!({"hooks":{
            "PreToolUse":[
                group("Bash", &record("pre")),
                // Blocks although it prints more than Hull keeps.
                {"matcher":"Bash", "hooks":[{"type":"command", "command":native("head -c 100000 /dev/zero | tr '\\0' x; exit 2", "[Console]::Write('x' * 100000); exit 2"), "if":"Bash(rm *)"}]},
                {"matcher":"Write", "hooks":[{"type":"command", "command":rewrite, "if":"Write(a.txt)"}]},
                // A broken guard is shown and lets the call run.
                group("Bash", "exit 1"),
            ],
            "PostToolUse":[group("Write|Edit", &record("post")), group("Bash", native("echo 'lint first' >&2; exit 2", "[Console]::Error.WriteLine('lint first'); exit 2"))],
            "SessionStart":[group("startup|clear", native(r#"printf 'session context %s\n' "$(sed 's/.*"source":"\([a-z]*\)".*/\1/')" | tee -a "$CLAUDE_PROJECT_DIR/sessions""#, r#"$eventData = [Console]::In.ReadToEnd() | ConvertFrom-Json; $line = "session context $($eventData.source)`n"; [IO.File]::AppendAllText(([IO.Path]::Combine($env:CLAUDE_PROJECT_DIR, 'sessions')), $line); [Console]::Write($line)"#))],
        }}))
        .unwrap(),
    )
    .unwrap();
    let provider = Arc::new(ScriptedProvider::new(vec![
        tool_calls_turn(&[
            ("run", "shell", serde_json::json!({"command":"echo hi"})),
            (
                "remove",
                "shell",
                serde_json::json!({"command":"if true; then rm -f nothing; fi"}),
            ),
            (
                "write",
                "project.write_file",
                serde_json::json!({"path":"a.txt", "content":"draft", "expected_hash":null}),
            ),
            // Fails: the rewritten write finds the file already there, so nothing runs after it.
            (
                "again",
                "project.write_file",
                serde_json::json!({"path":"a.txt", "content":"draft", "expected_hash":null}),
            ),
            (
                "patch",
                "project.apply_patch",
                serde_json::json!({"patch":"*** Begin Patch\n*** Add File: b.txt\n+b\n*** Add File: c.txt\n+c\n*** End Patch"}),
            ),
        ]),
        text_turn("done"),
        text_turn("again"),
        text_turn("fresh"),
    ]));
    let (project, seat) = (ProjectId::new(), SeatId::new());
    let runtime = test_runtime_with_hooks_and_tools(
        root.path(),
        &project_root,
        &user_data,
        provider.clone(),
        vec![
            ToolRegistration::project_shell(project),
            ToolRegistration::project_file_write(project),
            ToolRegistration::project_apply_patch(project),
        ],
    )
    .await;
    runtime
        .create_project(project, "Hooks".into(), project_root.clone())
        .await
        .unwrap();
    create_test_seat(&runtime, project, seat).await;
    let turn = |prompt: &'static str| {
        let runtime = runtime.clone();
        async move {
            let (task, run) = (TaskId::new(), RunId::new());
            runtime
                .create_task(project, task, prompt.into(), seat)
                .await
                .unwrap();
            run_task(&runtime, run, project, task, seat, prompt, 64)
                .await
                .unwrap();
            run
        }
    };

    let first = turn("Work").await;
    turn("Continue").await;
    runtime
        .clear_transcript_context(Some(project), seat)
        .await
        .unwrap();
    turn("Start over").await;

    let logged = |log: &str| {
        fs::read_to_string(project_root.join(log))
            .unwrap()
            .lines()
            .filter(|line| !line.is_empty())
            .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
            .collect::<Vec<_>>()
    };
    let pre = logged("pre");
    assert_eq!(pre.len(), 2, "{pre:?}");
    assert_eq!(pre[0]["tool_name"], "Bash");
    assert_eq!(pre[0]["tool_input"]["command"], "echo hi");
    assert_eq!(pre[0]["permission_mode"], "bypassPermissions");
    let file = |name: &str| project_root.join(name).display().to_string();
    let post = logged("post");
    let written = post
        .iter()
        .map(|event| {
            assert_eq!(event["tool_name"], "Write");
            assert!(event["tool_response"].is_object(), "{event}");
            event["tool_input"]["file_path"]
                .as_str()
                .unwrap()
                .to_owned()
        })
        .collect::<Vec<_>>();
    assert_eq!(written, [file("a.txt"), file("b.txt"), file("c.txt")]);
    assert_eq!(fs::read_to_string(file("a.txt")).unwrap(), "rewritten");
    // Only the `rm` part of a command line is denied.
    let transcript = runtime.load_transcript_history(first).await.unwrap();
    let denied = transcript
        .iter()
        .flat_map(Message::content)
        .filter(|block| matches!(block, ContentBlock::ToolResult(result) if matches!(result.outcome(), ToolOutcome::Denied { .. })))
        .count();
    assert_eq!(denied, 1);
    assert!(hook_transcript_text(&transcript).contains("PreToolUse hook failed (exit 1)"));
    // Once per session, with its context repeated on the turns between.
    assert_eq!(
        fs::read_to_string(project_root.join("sessions")).unwrap(),
        "session context startup\nsession context clear\n"
    );
    provider.requests(|requests| {
        for (request, context) in [
            (1, "lint first"),
            (2, "session context startup"),
            (3, "session context clear"),
        ] {
            assert!(hook_transcript_text(&requests[request].messages).contains(context));
        }
    });
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[cfg(unix)]
#[tokio::test]
async fn stop_ends_a_turn_whose_setup_read_will_not_open() {
    use std::os::unix::{ffi::OsStrExt, fs::OpenOptionsExt};

    let (root, project_root, user_data) = hook_roots();
    let provider = Arc::new(ScriptedProvider::new(vec![text_turn("after")]));
    let runtime = test_runtime_with_hooks(root.path(), &project_root, &user_data, provider).await;
    let (project, seat, task) = (ProjectId::new(), SeatId::new(), TaskId::new());
    create_project_and_task(&runtime, project, seat, task).await;
    let settings = project_root.join("hooks.json");
    let name = std::ffi::CString::new(settings.as_os_str().as_bytes()).unwrap();
    // SAFETY: name is a valid NUL-terminated path owned for the call.
    assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
    let run = RunId::new();
    let generation = {
        let runtime = runtime.clone();
        tokio::spawn(async move { run_task(&runtime, run, project, task, seat, "first", 64).await })
    };
    // A writer can open only once setup is reading; holding it keeps that read from ending.
    let mut writer = None;
    eventually("setup should be reading the FIFO", || {
        writer = fs::OpenOptions::new()
            .write(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(&settings)
            .ok();
        std::future::ready(writer.is_some())
    })
    .await;

    timeout(Duration::from_secs(10), runtime.stop_seat(project, seat))
        .await
        .expect("Stop must not wait for the read")
        .unwrap();
    assert!(generation.await.unwrap().is_err());
    let record = runtime.run_record(Some(project), run).await.unwrap();
    assert_eq!(record.unwrap().state, RunState::Cancelled);

    fs::remove_file(&settings).unwrap();
    timeout(
        Duration::from_secs(10),
        run_task(&runtime, RunId::new(), project, task, seat, "second", 64),
    )
    .await
    .expect("the stuck read must not hold up the next turn")
    .unwrap();
    drop(writer);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
