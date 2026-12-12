use std::sync::Arc;

use hull_core::{
    ContentBlock, Message, MessageId, ProjectId, Role, RunId, Scope, SeatId, TaskId, ToolCall,
    ToolOutcome, ToolSchema,
};
use hull_providers::{ProviderId, Route, RouteId};
use hull_runtime::{
    ProviderRegistration, Runtime, RuntimeTool, SeatMessageExecution, ShutdownMode,
    ToolExecutionContext, ToolFuture, ToolRegistration, host_tool_registrations,
    testing::{ScriptedProvider, tool_turn},
};
use tokio_util::sync::CancellationToken;

struct SignalTool {
    project: ProjectId,
    schema: ToolSchema,
    entered: Arc<tokio::sync::Notify>,
}

impl RuntimeTool for SignalTool {
    fn schema(&self) -> &ToolSchema {
        &self.schema
    }
    fn project_scope(&self) -> Option<ProjectId> {
        Some(self.project)
    }
    fn invoke(&self, _: ToolExecutionContext, _: ToolCall, _: CancellationToken) -> ToolFuture<'_> {
        Box::pin(async move {
            self.entered.notify_one();
            Ok(ToolOutcome::Success { content: vec![] })
        })
    }
}

#[tokio::test]
async fn cancelling_code_mode_interrupts_javascript_and_drains_worker() {
    let scratch = tempfile::tempdir().unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let run = RunId::new();
    let route = RouteId::from("code-cancel");
    let provider_id = ProviderId::from("code-cancel-provider");
    let entered = Arc::new(tokio::sync::Notify::new());
    let mut schema = host_tool_registrations(project, scratch.path(), scratch.path())
        .into_iter()
        .find(|tool| tool.schema().name == "project.list_seats")
        .unwrap()
        .schema()
        .clone();
    schema.name = "signal".into();
    let provider = Arc::new(ScriptedProvider::new(vec![tool_turn(
        "code",
        "code_mode",
        serde_json::json!({
            "code":"await tools.signal({}); while (true) {}"
        }),
    )]));
    let runtime = Runtime::open_with_tools(
        scratch.path(),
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
        vec![ToolRegistration::new(Arc::new(SignalTool {
            project,
            schema,
            entered: entered.clone(),
        }))],
        None,
    )
    .await
    .unwrap();
    runtime
        .create_project(project, "Project".into(), scratch.path().to_path_buf())
        .await
        .unwrap();
    runtime
        .create_seat(project, seat, "Seat".into(), "worker".into())
        .await
        .unwrap();
    runtime
        .create_task(project, task, "Task".into(), seat)
        .await
        .unwrap();
    let generating = {
        let runtime = runtime.clone();
        tokio::spawn(async move {
            runtime
                .generate(
                    seat,
                    SeatMessageExecution {
                        run,
                        work: Some((Scope::of_project(project), task)),
                        route,
                        max_output_tokens: None,
                    },
                    vec![Message::new(
                        MessageId::new(),
                        Role::User,
                        vec![ContentBlock::Text {
                            text: "Run code".into(),
                        }],
                    )],
                    None,
                )
                .await
        })
    };
    tokio::time::timeout(std::time::Duration::from_secs(5), entered.notified())
        .await
        .unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(5), runtime.cancel(run))
        .await
        .unwrap()
        .unwrap();
    drop(generating.await.unwrap());
    tokio::time::timeout(
        std::time::Duration::from_secs(5),
        runtime.shutdown(ShutdownMode::Drain),
    )
    .await
    .unwrap()
    .unwrap();
}

/// Runs `code` in code mode with a `signal` tool and returns the tool result the model saw.
async fn code_mode_result(code: &str) -> String {
    let scratch = tempfile::tempdir().unwrap();
    let project = ProjectId::new();
    let (seat, task, run) = (SeatId::new(), TaskId::new(), RunId::new());
    let route = RouteId::from("code-result");
    let provider_id = ProviderId::from("code-result-provider");
    let mut schema = host_tool_registrations(project, scratch.path(), scratch.path())
        .into_iter()
        .find(|tool| tool.schema().name == "project.list_seats")
        .unwrap()
        .schema()
        .clone();
    schema.name = "signal".into();
    let provider = Arc::new(ScriptedProvider::new(vec![
        tool_turn("code", "code_mode", serde_json::json!({"code": code})),
        hull_runtime::testing::text_turn("done"),
    ]));
    let runtime = Runtime::open_with_tools(
        scratch.path(),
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
            adapter: provider.clone(),
        }],
        vec![ToolRegistration::new(Arc::new(SignalTool {
            project,
            schema,
            entered: Arc::new(tokio::sync::Notify::new()),
        }))],
        None,
    )
    .await
    .unwrap();
    runtime
        .create_project(project, "Project".into(), scratch.path().to_path_buf())
        .await
        .unwrap();
    runtime
        .create_seat(project, seat, "Seat".into(), "worker".into())
        .await
        .unwrap();
    runtime
        .create_task(project, task, "Task".into(), seat)
        .await
        .unwrap();
    runtime
        .generate(
            seat,
            SeatMessageExecution {
                run,
                work: Some((Scope::of_project(project), task)),
                route,
                max_output_tokens: None,
            },
            vec![Message::new(
                MessageId::new(),
                Role::User,
                vec![ContentBlock::Text {
                    text: "Run code".into(),
                }],
            )],
            None,
        )
        .await
        .unwrap();
    provider.requests(|requests| {
        requests
            .last()
            .unwrap()
            .messages
            .iter()
            .flat_map(Message::content)
            .filter_map(|block| match block {
                ContentBlock::ToolResult(result) => Some(format!("{:?}", result.outcome())),
                _ => None,
            })
            .collect()
    })
}

#[tokio::test]
async fn a_script_error_keeps_the_calls_that_finished_and_omits_an_empty_list() {
    let failed = code_mode_result("await tools.signal({}); throw new Error('boom');").await;
    assert!(
        failed.contains("boom") && failed.contains("signal: success"),
        "{failed}"
    );
    let early = code_mode_result("throw new Error('early');").await;
    assert!(
        early.contains("early") && !early.contains("Tool calls"),
        "{early}"
    );
    let ok = code_mode_result("return 1;").await;
    assert!(!ok.contains("Tool calls"), "{ok}");
}
