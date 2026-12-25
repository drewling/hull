use hull_core::{ContentBlock, Message, ProjectId, Role, RunId, Scope, SeatId, TaskId};
use hull_providers::{ProviderId, Route, RouteId};
use hull_runtime::{
    ProviderRegistration, Runtime, SeatMessageExecution, ShutdownMode, ToolRegistration,
    testing::{ScriptedProvider, text_turn, tool_calls_turn, tool_turn, with_usage},
};
use hull_store::Store;
use std::sync::Arc;
use tempfile::TempDir;

mod archived_target;
mod task_scope;
mod team_management;

#[tokio::test]
async fn admitted_message_to_named_teammate_is_saved_during_drain() {
    let root = TempDir::new().unwrap();
    let started = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    let provider = Arc::new(
        ScriptedProvider::new(vec![
            tool_turn(
                "message",
                "send_message",
                serde_json::json!({"to":"Teammate", "text":"Continue the work"}),
            ),
            text_turn("Sent"),
        ])
        .with_gate(started.clone(), release.clone()),
    );
    let (seat, task, recipient) = (SeatId::new(), TaskId::new(), SeatId::new());
    let (runtime, project, route) = drain_fixture(
        &root,
        provider.clone(),
        |project| vec![ToolRegistration::project_send_message(project)],
        (seat, task),
    )
    .await;
    runtime
        .create_seat(project, recipient, "Teammate".into(), "worker".into())
        .await
        .unwrap();
    let running = runtime.clone();
    let turn = tokio::spawn(async move {
        running
            .generate(
                seat,
                SeatMessageExecution {
                    run: RunId::new(),
                    work: Some((Scope::new(project, None, None).unwrap(), task)),
                    route,
                    max_output_tokens: Some(128),
                },
                vec![Message::from_text(Role::User, "Send a message")],
                None,
            )
            .await
    });
    tokio::time::timeout(std::time::Duration::from_secs(10), started.notified())
        .await
        .unwrap();
    let shutdown = runtime.shutdown(ShutdownMode::Drain);
    tokio::pin!(shutdown);
    assert!(futures_util::poll!(shutdown.as_mut()).is_pending());
    release.notify_one();
    tokio::time::timeout(std::time::Duration::from_secs(10), started.notified())
        .await
        .unwrap();
    provider.requests(|requests| assert!(requests[1].messages.iter().flat_map(Message::content).any(|block|
        matches!(block, ContentBlock::ToolResult(result) if matches!(result.outcome(), hull_core::ToolOutcome::Success { content } if content.iter().any(|item| matches!(item, ContentBlock::Text { text } if text.contains("Message accepted for delivery"))))))));
    release.notify_one();
    turn.await.unwrap().unwrap();
    shutdown.await.unwrap();
    let store = Store::open(root.path().join("hull.sqlite")).unwrap();
    let pending = store.pending_messages(Some(project)).unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].seat, recipient);
    assert_eq!(pending[0].from_seat, seat);
    assert!(pending[0].work.is_some_and(|(scope, _)| scope == project));
    assert_eq!(
        pending[0].display_text.as_deref(),
        Some("Continue the work")
    );
    assert!(pending[0].text.starts_with("Continue the work\n\n"));
}

/// Holds one model response that calls `calls`, starts Drain, then releases it: every tool call in
/// the already-admitted turn must still succeed, while a new public read is rejected.
async fn drain_fixture(
    root: &TempDir,
    provider: Arc<ScriptedProvider>,
    tools: fn(ProjectId) -> Vec<ToolRegistration>,
    (seat, task): (SeatId, TaskId),
) -> (Runtime, ProjectId, RouteId) {
    drain_fixture_at(root, provider, tools, (seat, task, ProjectId::new()), None).await
}

async fn drain_fixture_at(
    root: &TempDir,
    provider: Arc<ScriptedProvider>,
    tools: fn(ProjectId) -> Vec<ToolRegistration>,
    (seat, task, project): (SeatId, TaskId, ProjectId),
    pod: Option<hull_core::PodId>,
) -> (Runtime, ProjectId, RouteId) {
    let route = RouteId::from("primary");
    if let Some(pod) = pod {
        let store = Store::open(root.path().join("hull.sqlite")).unwrap();
        store
            .create_project(project, "Team", &root.path().canonicalize().unwrap())
            .unwrap();
        store
            .create_pod(hull_core::CreatePodInput {
                project,
                pod,
                name: "Build".into(),
                actor: hull_core::Actor::User,
            })
            .unwrap();
    }
    let (routes, providers) =
        crate::scripted_registry(route.clone(), "primary", "scripted", provider);
    let runtime = Runtime::open_with_tools(root.path(), routes, providers, tools(project), None)
        .await
        .unwrap();
    if pod.is_some() {
        runtime.pin_project_roots().await.unwrap();
    } else {
        runtime
            .create_project(project, "Team".into(), root.path().into())
            .await
            .unwrap();
    }
    runtime
        .create_seat(project, seat, "Worker".into(), "worker".into())
        .await
        .unwrap();
    runtime
        .create_task(project, task, "Manage team".into(), seat)
        .await
        .unwrap();
    (runtime, project, route)
}

#[tokio::test]
async fn configured_tools_cannot_shadow_common_cross_project_tools() {
    let root = TempDir::new().unwrap();
    for name in [
        "list_projects",
        "answer_decision",
        "project.list_dir",
        "project.create_pod",
        "project.create_seat",
        "project.create_mission",
    ] {
        let registration = ToolRegistration::bounded_process(
            ProjectId::new(),
            root.path(),
            name,
            "/bin/echo",
            vec![],
            hull_runtime::ProcessLimits {
                timeout: std::time::Duration::from_secs(1),
                max_input_bytes: 100,
                max_output_bytes: 100,
                max_fixed_args_bytes: 100,
                max_fixed_args_count: 1,
            },
        )
        .unwrap();
        let data_dir = root.path().join(name);
        std::fs::create_dir(&data_dir).unwrap();
        let runtime =
            Runtime::open_with_tools(&data_dir, vec![], vec![], vec![registration], None).await;
        assert!(matches!(
            runtime,
            Err(hull_runtime::RuntimeError::InvalidToolRegistration)
        ));
    }
}

async fn run_team_request(runtime: &Runtime, project: ProjectId, seat: SeatId, route: &RouteId) {
    let task = TaskId::new();
    runtime
        .create_task(project, task, "Manage team".into(), seat)
        .await
        .unwrap();
    runtime
        .generate(
            seat,
            SeatMessageExecution {
                run: RunId::new(),
                work: Some((Scope::new(project, None, None).unwrap(), task)),
                route: route.clone(),
                max_output_tokens: Some(128),
            },
            vec![Message::from_text(
                Role::User,
                "List seats and create a pod",
            )],
            None,
        )
        .await
        .unwrap();
}
