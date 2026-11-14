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
            CommandId::new(),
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
        vec![ToolRegistration::project_complete_work(project)],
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
