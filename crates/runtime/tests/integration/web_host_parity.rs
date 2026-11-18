use std::sync::Arc;

use hull_core::{
    CommandId, ContentBlock, Message, MessageId, ProjectId, Role, RunId, Scope, SeatId, TaskId,
    ToolOutcome,
};
use hull_providers::{ProviderId, ProviderSearchResult, Route, RouteId};
use hull_runtime::{
    DeliverSeatMessageInput, ProviderRegistration, Runtime, SeatMessageExecution, ShutdownMode,
    host_tool_registrations,
    testing::{ScriptedProvider, text_turn, tool_turn},
};
use hull_store::Store;

struct CustomWebTool(hull_core::ToolSchema);

impl hull_runtime::RuntimeTool for CustomWebTool {
    fn schema(&self) -> &hull_core::ToolSchema {
        &self.0
    }

    fn invoke(
        &self,
        _context: hull_runtime::ToolExecutionContext,
        _call: hull_core::ToolCall,
        _cancellation: tokio_util::sync::CancellationToken,
    ) -> hull_runtime::ToolFuture<'_> {
        Box::pin(async { Ok(ToolOutcome::Cancelled) })
    }
}

#[tokio::test]
async fn custom_host_tool_with_builtin_web_schema_still_conflicts_with_project_registration() {
    let scratch = tempfile::tempdir().unwrap();
    let project = ProjectId::new();
    let schema = host_tool_registrations(project, scratch.path(), scratch.path())
        .into_iter()
        .find(|tool| tool.schema().name == "web_search")
        .unwrap()
        .schema()
        .clone();
    let runtime = Runtime::new_with_tools(
        Store::open(scratch.path().join("hull.sqlite")).unwrap(),
        scratch.path().join("artifacts"),
        vec![],
        vec![],
        vec![hull_runtime::ToolRegistration::new(Arc::new(
            CustomWebTool(schema),
        ))],
        None,
    )
    .unwrap();
    runtime
        .create_project(
            CommandId::new(),
            project,
            "Garden".into(),
            scratch.path().into(),
        )
        .await
        .unwrap();
    assert!(matches!(
        runtime
            .register_host_project_context(scratch.path(), project)
            .await,
        Err(hull_runtime::OpenHostRuntimeError::Runtime(
            hull_runtime::RuntimeError::InvalidToolRegistration
        ))
    ));
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn project_free_host_can_register_a_project_with_web_tools() {
    let scratch = tempfile::tempdir().unwrap();
    let environment = hull_runtime::capture_login_shell_environment(
        std::path::Path::new("/bin/sh"),
        vec![("HOME".into(), scratch.path().as_os_str().to_owned())],
        tokio_util::sync::CancellationToken::new(),
    )
    .await
    .unwrap();
    let opened = hull_runtime::open_project_free_host_runtime(scratch.path(), environment)
        .await
        .unwrap();
    let project = ProjectId::new();
    opened
        .runtime
        .create_project(
            CommandId::new(),
            project,
            "Garden".into(),
            scratch.path().into(),
        )
        .await
        .unwrap();
    opened
        .runtime
        .register_host_project_context(scratch.path(), project)
        .await
        .unwrap();
    opened.runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "Compare both seat kinds, routes and tool results in one shared Runtime."
)]
async fn hull_and_project_seat_receive_and_invoke_the_same_web_tools() {
    let scratch = tempfile::tempdir().unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let provider = Arc::new(
        ScriptedProvider::new(vec![
            tool_turn(
                "host-fetch",
                "web_fetch",
                serde_json::json!({"url":"not a URL"}),
            ),
            tool_turn(
                "host-search",
                "web_search",
                serde_json::json!({"query":"host query"}),
            ),
            text_turn("Host done"),
            tool_turn(
                "seat-fetch",
                "web_fetch",
                serde_json::json!({"url":"not a URL"}),
            ),
            tool_turn(
                "seat-search",
                "web_search",
                serde_json::json!({"query":"project query"}),
            ),
            text_turn("Seat done"),
        ])
        .with_native_search(vec![ProviderSearchResult {
            title: "Native result".into(),
            url: "https://example.invalid/source".into(),
            snippet: "Scripted result".into(),
        }]),
    );
    let host_route = RouteId::from("web-host-route");
    let project_route = RouteId::from("web-project-route");
    let provider_id = ProviderId::from("web-parity-provider");
    let runtime = Runtime::new_with_tools(
        Store::open(scratch.path().join("hull.sqlite")).unwrap(),
        scratch.path().join("artifacts"),
        [host_route.clone(), project_route.clone()]
            .into_iter()
            .map(|route| {
                Route::new(
                    route,
                    provider_id.clone(),
                    "https://example.invalid",
                    "scripted",
                    None,
                )
            })
            .collect(),
        vec![ProviderRegistration {
            id: provider_id,
            name: "scripted".into(),
            adapter: provider.clone(),
        }],
        host_tool_registrations(project, scratch.path(), scratch.path())
            .into_iter()
            .filter(|tool| matches!(tool.schema().name.as_str(), "web_search" | "web_fetch"))
            .collect(),
        None,
    )
    .unwrap();
    runtime
        .create_project(
            CommandId::new(),
            project,
            "Garden".into(),
            scratch.path().into(),
        )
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
        .create_task(CommandId::new(), project, task, "Web".into(), seat)
        .await
        .unwrap();
    runtime
        .register_host_project_context(scratch.path(), project)
        .await
        .unwrap();
    for (target, work, route) in [
        (runtime.hull_seat_id(), None, host_route.clone()),
        (
            seat,
            Some((Scope::of_project(project), task)),
            project_route.clone(),
        ),
    ] {
        runtime
            .send_to_seat(DeliverSeatMessageInput {
                command_id: CommandId::new(),
                seat: target,
                message: Message::new(
                    MessageId::new(),
                    Role::User,
                    vec![ContentBlock::Text {
                        text: "Fetch".into(),
                    }],
                ),
                execution: SeatMessageExecution {
                    run: RunId::new(),
                    work,
                    route,
                    max_output_tokens: None,
                },
            })
            .await
            .unwrap()
            .wait_for_completion()
            .await
            .unwrap();
    }
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    provider.native_requests(|requests| {
        assert_eq!(
            requests,
            [
                (host_route, "host query".into()),
                (project_route, "project query".into())
            ]
        );
    });
    provider.requests(|requests| {
        assert_eq!(requests.len(), 6);
        for name in ["web_fetch", "web_search"] {
            assert_eq!(requests[0].tools.iter().filter(|tool| tool.name == name).count(), 1, "Host schema must be unique");
            assert_eq!(requests[3].tools.iter().filter(|tool| tool.name == name).count(), 1, "project schema must be unique");
            let host = requests[0].tools.iter().find(|tool| tool.name == name).unwrap();
            let project = requests[3].tools.iter().find(|tool| tool.name == name).unwrap();
            assert_eq!(host.schema, project.schema);
        }
        for (catalog, continuation) in [(3, 5), (0, 2)] {
            let names = requests[catalog]
                .tools
                .iter()
                .map(|tool| tool.name.as_str())
                .collect::<Vec<_>>();
            let outcomes = requests[continuation]
                .messages
                .iter()
                .flat_map(Message::content)
                .filter_map(|block| match block {
                    ContentBlock::ToolResult(result) => Some(result.outcome()),
                    _ => None,
                })
                .collect::<Vec<_>>();
            assert!(names.contains(&"web_fetch") && names.contains(&"web_search"), "catalog {catalog}: {names:?}");
            assert!(outcomes.iter().any(|outcome| matches!(outcome, ToolOutcome::Error { code, .. } if code == "invalid_url")), "outcomes {outcomes:?}");
            assert!(outcomes.iter().any(|outcome| matches!(outcome, ToolOutcome::Success { content } if content.iter().any(|block| matches!(block, ContentBlock::Text { text } if text.contains("Scripted result") && text.contains("scripted-native"))))), "outcomes {outcomes:?}");
        }
    });
}
