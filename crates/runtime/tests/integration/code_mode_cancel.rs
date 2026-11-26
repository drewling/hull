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
use hull_store::Store;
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
    let runtime = Runtime::new_with_tools(
        Store::open(scratch.path().join("hull.sqlite")).unwrap(),
        scratch.path().join("artifacts"),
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
