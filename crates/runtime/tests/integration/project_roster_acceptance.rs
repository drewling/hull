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
    let (project, route) = (ProjectId::new(), RouteId::from("primary"));
    let (routes, providers) =
        crate::scripted_registry(route.clone(), "primary", "scripted", provider.clone());
    let tools = vec![ToolRegistration::project_send_message(project)];
    let runtime = Runtime::open_with_tools(root.path(), routes, providers, tools, None)
        .await
        .unwrap();
    runtime
        .create_project(project, "Team".into(), root.path().into())
        .await
        .unwrap();
    for (seat, name) in [(seat, "Worker"), (recipient, "Teammate")] {
        runtime
            .create_seat(project, seat, name.into(), "worker".into())
            .await
            .unwrap();
    }
    runtime
        .create_task(project, task, "Manage team".into(), seat)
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
                    max_output_tokens: Some(128),
                },
                route,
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

/// A host tool registered under `name`, which Runtime must refuse to open with.
struct Named(hull_core::ToolSchema);

impl hull_runtime::RuntimeTool for Named {
    fn schema(&self) -> &hull_core::ToolSchema {
        &self.0
    }

    fn invoke(
        &self,
        _: hull_runtime::ToolExecutionContext,
        _: hull_core::ToolCall,
        _: tokio_util::sync::CancellationToken,
    ) -> hull_runtime::ToolFuture<'_> {
        Box::pin(async { Err(hull_runtime::ToolFailure) })
    }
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
        let schema = serde_json::json!({"type": "object"});
        let registration = ToolRegistration::new(Arc::new(Named(hull_core::ToolSchema {
            name: name.into(),
            version: 1,
            schema_hash: hull_core::ContentHash::sha256(schema.to_string().as_bytes()),
            schema,
        })));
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
                max_output_tokens: Some(128),
            },
            route.clone(),
            vec![Message::from_text(
                Role::User,
                "List seats and create a pod",
            )],
            None,
        )
        .await
        .unwrap();
}
