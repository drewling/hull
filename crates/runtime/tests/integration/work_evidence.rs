use hull_core::{
    CommandId, ContentBlock, ContentHash, Message, MessageId, ProjectId, Role, RunId, Scope,
    SeatId, TaskId, ToolOutcome,
};
use hull_providers::{ProviderId, Route, RouteId};
use hull_runtime::{
    ProviderRegistration, Runtime, SeatMessageExecution, ShutdownMode, ToolRegistration,
    testing::{ScriptedProvider, text_turn, tool_turn},
};
use hull_store::Store;
use std::sync::Arc;

#[tokio::test]
async fn admitted_work_completion_finishes_during_drain() {
    assert_outcome_during_drain(
        "project.complete_work",
        serde_json::json!({"result":"Finished"}),
    )
    .await;
}

#[tokio::test]
async fn admitted_work_cancellation_finishes_during_drain() {
    assert_outcome_during_drain(
        "project.cancel_work",
        serde_json::json!({"reason":"No longer needed"}),
    )
    .await;
}

async fn assert_outcome_during_drain(tool: &str, args: serde_json::Value) {
    let root = tempfile::tempdir().unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let started = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    let provider = Arc::new(
        ScriptedProvider::new(vec![tool_turn("outcome", tool, args), text_turn("Done")])
            .with_gate(started.clone(), release.clone()),
    );
    let runtime = fixture(&root, project, seat, task, provider.clone()).await;
    let turn = start_turn(runtime.clone(), project, seat, task);
    tokio::time::timeout(std::time::Duration::from_secs(10), started.notified())
        .await
        .unwrap();
    let shutdown = runtime.shutdown(ShutdownMode::Drain);
    tokio::pin!(shutdown);
    assert!(futures_util::poll!(shutdown.as_mut()).is_pending());
    assert!(matches!(
        runtime.work_snapshot(project, task, 100).await,
        Err(hull_runtime::RuntimeError::ShuttingDown)
    ));
    release.notify_one();
    tokio::time::timeout(std::time::Duration::from_secs(10), started.notified())
        .await
        .unwrap();
    provider.requests(|requests| assert!(requests[1].messages.iter().flat_map(Message::content).any(|content|
        matches!(content, ContentBlock::ToolResult(result) if matches!(result.outcome(), ToolOutcome::Success { .. }))),
        "{tool} should succeed during Drain"));
    release.notify_one();
    turn.await.unwrap().unwrap();
    shutdown.await.unwrap();
    let store = Store::open(root.path().join("store.sqlite")).unwrap();
    let snapshot = store.work_snapshot(project, task, 100).unwrap();
    if tool == "project.complete_work" {
        assert!(snapshot.completion.is_some());
    } else {
        assert!(snapshot.cancellation.is_some());
    }
}

fn start_turn(
    runtime: Runtime,
    project: ProjectId,
    seat: SeatId,
    task: TaskId,
) -> tokio::task::JoinHandle<Result<(), hull_runtime::RuntimeError>> {
    tokio::spawn(async move {
        runtime
            .generate(
                seat,
                SeatMessageExecution {
                    run: RunId::new(),
                    work: Some((Scope::new(project, None, None).unwrap(), task)),
                    route: RouteId::from("primary"),
                    max_output_tokens: Some(128),
                },
                vec![Message::new(
                    MessageId::new(),
                    Role::User,
                    vec![ContentBlock::Text {
                        text: "Do work".into(),
                    }],
                )],
                None,
            )
            .await
    })
}

#[tokio::test]
async fn generated_evidence_over_one_mebibyte_can_complete_work() {
    let root = tempfile::tempdir().unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let provider = Arc::new(ScriptedProvider::new(vec![]));
    let runtime = fixture(&root, project, seat, task, provider).await;
    let message = Message::new(
        MessageId::new(),
        Role::Assistant,
        vec![ContentBlock::Text {
            text: "a".repeat(1_048_577),
        }],
    );
    let evidence = runtime
        .write_work_evidence_artifact(project, RunId::new(), &message)
        .await
        .unwrap();
    assert!(matches!(
        runtime
            .set_work_execution_input(project, task, 0, evidence.clone())
            .await,
        Err(hull_runtime::RuntimeError::ArtifactWrite)
    ));
    runtime
        .complete_work_with_evidence(project, task, seat, vec![evidence.clone()])
        .await
        .unwrap();
    let snapshot = runtime.work_snapshot(project, task, 100).await.unwrap();
    assert_eq!(snapshot.state, hull_core::TaskState::Completed);
    assert_eq!(snapshot.evidence[0].artifact, evidence);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn ordinary_large_final_reply_completes_its_source_work() {
    let root = tempfile::tempdir().unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let text = "a".repeat(1_048_577);
    let provider = Arc::new(ScriptedProvider::new(vec![text_turn(&text)]));
    let runtime = fixture(&root, project, seat, task, provider).await;
    start_turn(runtime.clone(), project, seat, task)
        .await
        .unwrap()
        .unwrap();
    let snapshot = runtime.work_snapshot(project, task, 100).await.unwrap();
    assert_eq!(snapshot.state, hull_core::TaskState::Completed);
    assert_eq!(snapshot.evidence.len(), 1);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn changed_missing_symlinked_or_other_project_evidence_is_rejected() {
    use std::io::{Seek, SeekFrom, Write};
    for failure in ["changed", "missing", "symlink", "wrong-project"] {
        let root = tempfile::tempdir().unwrap();
        let project = ProjectId::new();
        let seat = SeatId::new();
        let task = TaskId::new();
        let runtime = fixture(
            &root,
            project,
            seat,
            task,
            Arc::new(ScriptedProvider::new(vec![])),
        )
        .await;
        let message = Message::new(
            MessageId::new(),
            Role::Assistant,
            vec![ContentBlock::Text {
                text: "a".repeat(1_048_577),
            }],
        );
        let artifact_project = if failure == "wrong-project" {
            ProjectId::new()
        } else {
            project
        };
        let evidence = runtime
            .write_work_evidence_artifact(artifact_project, RunId::new(), &message)
            .await
            .unwrap();
        let path = root.path().join("artifacts").join(evidence.path.as_str());
        match failure {
            "changed" => {
                let mut file = std::fs::OpenOptions::new().write(true).open(&path).unwrap();
                file.seek(SeekFrom::End(-1)).unwrap();
                file.write_all(b"!").unwrap();
            }
            "missing" => std::fs::remove_file(&path).unwrap(),
            "wrong-project" => {}
            "symlink" => {
                let other = root.path().join("outside-artifacts");
                std::fs::rename(&path, &other).unwrap();
                std::os::unix::fs::symlink(other, &path).unwrap();
            }
            _ => unreachable!(),
        }
        assert!(matches!(
            runtime
                .complete_work_with_evidence(project, task, seat, vec![evidence])
                .await,
            Err(hull_runtime::RuntimeError::ArtifactWrite)
        ));
        let snapshot = runtime.work_snapshot(project, task, 100).await.unwrap();
        assert_eq!(snapshot.state, hull_core::TaskState::Pending);
        assert!(snapshot.evidence.is_empty());
        runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    }
}

#[tokio::test]
async fn project_file_is_not_silently_accepted_as_completion_evidence() {
    let root = tempfile::tempdir().unwrap();
    std::fs::write(root.path().join("hello.txt"), b"Hi there!\n").unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let provider = Arc::new(ScriptedProvider::new(vec![
        tool_turn(
            "bad-evidence",
            "project.complete_work",
            serde_json::json!({
                "result":"Created hello.txt", "evidence":[{"path":"hello.txt", "content_hash":ContentHash::sha256(b"Hi there!\n"), "media_type":"text/plain"}]
            }),
        ),
        tool_turn(
            "no-evidence",
            "project.complete_work",
            serde_json::json!({"result":"Created hello.txt", "evidence":[]}),
        ),
        text_turn("Completed"),
    ]));
    let runtime = fixture(&root, project, seat, task, provider.clone()).await;
    runtime
        .generate(
            seat,
            SeatMessageExecution {
                run: RunId::new(),
                work: Some((Scope::new(project, None, None).unwrap(), task)),
                route: RouteId::from("primary"),
                max_output_tokens: Some(128),
            },
            vec![Message::new(
                MessageId::new(),
                Role::User,
                vec![ContentBlock::Text {
                    text: "Create the greeting".into(),
                }],
            )],
            None,
        )
        .await
        .unwrap();
    provider.requests(|requests| {
        let schema = requests[0].tools.iter().find(|tool| tool.name == "project.complete_work").unwrap().schema.to_string();
        assert!(schema.contains("project files are not artifact references"));
        assert!(requests[1].messages.iter().flat_map(Message::content).any(|content|
            matches!(content, ContentBlock::ToolResult(result) if matches!(result.outcome(), ToolOutcome::Error { code, message } if code == "invalid_work_evidence" && message.contains("project files")))));
    });
    let snapshot = runtime.work_snapshot(project, task, 100).await.unwrap();
    let outcome = snapshot
        .completion
        .expect("explicit empty-evidence retry must complete");
    assert!(outcome.evidence.is_empty());
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn oversized_work_outcomes_disclose_utf8_and_serialized_limits_without_mutation() {
    let oversized_text = "é".repeat(4097);
    let evidence = serde_json::json!([{
        "path": "out.txt", "content_hash": ContentHash::sha256(b"out"), "media_type": "\\".repeat(40_000)
    }]);
    for (tool, args) in [
        (
            "project.complete_work",
            serde_json::json!({"result": oversized_text}),
        ),
        (
            "project.cancel_work",
            serde_json::json!({"reason": oversized_text}),
        ),
        (
            "project.complete_work",
            serde_json::json!({"result":"done", "evidence": evidence}),
        ),
        (
            "project.cancel_work",
            serde_json::json!({"reason":"done", "evidence": evidence}),
        ),
    ] {
        let root = tempfile::tempdir().unwrap();
        let (project, seat, task) = (ProjectId::new(), SeatId::new(), TaskId::new());
        let provider = Arc::new(ScriptedProvider::new(vec![
            tool_turn("oversized", tool, args),
            text_turn("No outcome recorded"),
        ]));
        let runtime = fixture(&root, project, seat, task, provider.clone()).await;
        start_turn(runtime.clone(), project, seat, task)
            .await
            .unwrap()
            .unwrap();
        provider.requests(|requests| {
            let schema = &requests[0].tools.iter().find(|schema| schema.name == tool).unwrap().schema;
            assert!(schema.to_string().contains("8192 UTF-8 bytes"));
            assert!(schema.to_string().contains("65536 bytes"));
            assert!(requests[1].messages.iter().flat_map(Message::content).any(|block| matches!(block,
                ContentBlock::ToolResult(result) if matches!(result.outcome(), ToolOutcome::Error { message, .. }
                    if message.contains("8192 UTF-8 bytes") && message.contains("65536 bytes") && message.contains("this call recorded no outcome")))));
        });
        let snapshot = runtime.work_snapshot(project, task, 100).await.unwrap();
        assert!(snapshot.completion.is_none() && snapshot.cancellation.is_none());
        runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    }
}

async fn fixture(
    root: &tempfile::TempDir,
    project: ProjectId,
    seat: SeatId,
    task: TaskId,
    provider: Arc<ScriptedProvider>,
) -> Runtime {
    let route = RouteId::from("primary");
    let provider_id = ProviderId::from("primary");
    let runtime = Runtime::new_with_tools(
        Store::open(root.path().join("store.sqlite")).unwrap(),
        root.path().join("artifacts"),
        vec![Route::new(
            route.clone(),
            provider_id.clone(),
            "https://example.invalid",
            "scripted",
            None,
        )],
        vec![ProviderRegistration {
            id: provider_id,
            name: "scripted".into(),
            adapter: provider,
        }],
        vec![
            ToolRegistration::project_complete_work(project),
            ToolRegistration::project_cancel_work(project),
        ],
        None,
    )
    .unwrap();
    runtime
        .create_project(CommandId::new(), project, "Team".into(), root.path().into())
        .await
        .unwrap();
    runtime
        .create_seat(
            CommandId::new(),
            project,
            seat,
            "Worker".into(),
            "worker".into(),
        )
        .await
        .unwrap();
    runtime
        .create_task(
            CommandId::new(),
            project,
            task,
            "Create greeting".into(),
            seat,
        )
        .await
        .unwrap();
    runtime
}
