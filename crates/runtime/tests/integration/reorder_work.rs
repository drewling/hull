use std::sync::Arc;

use hull_core::{
    CommandId, ContentBlock, Message, MessageId, ProjectId, Role, RunId, Scope, SeatId, TaskId,
    ToolOutcome,
};
use hull_providers::{ProviderId, Route, RouteId};
use hull_runtime::{
    DeliverSeatMessageInput, ProviderRegistration, Runtime, SeatMessageExecution, ToolRegistration,
    testing::{ScriptedProvider, text_turn, tool_calls_turn},
};
use hull_store::Store;

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "Host and project seat must observe the same durable work order and stale conflict."
)]
async fn host_and_worker_reorder_the_same_project_work_without_lost_updates() {
    let scratch = tempfile::tempdir().unwrap();
    let project = ProjectId::new();
    let worker = SeatId::new();
    let first = TaskId::new();
    let second = TaskId::new();
    let third = TaskId::new();
    let provider = Arc::new(ScriptedProvider::new(vec![
        tool_calls_turn(&[
            (
                "host-list",
                "project.list_active_work",
                serde_json::json!({"project_id":project}),
            ),
            (
                "host-move",
                "project.reorder_work",
                serde_json::json!({"project_id":project,"task_id":third,"before_task_id":first,"expected_order_revision":1}),
            ),
        ]),
        text_turn("Host reordered work"),
        tool_calls_turn(&[
            (
                "worker-list",
                "project.list_active_work",
                serde_json::json!({}),
            ),
            (
                "worker-stale",
                "project.reorder_work",
                serde_json::json!({"task_id":first,"before_task_id":null,"expected_order_revision":1}),
            ),
            (
                "worker-move",
                "project.reorder_work",
                serde_json::json!({"task_id":first,"before_task_id":null,"expected_order_revision":2}),
            ),
        ]),
        text_turn("Worker reordered work"),
    ]));
    let route = RouteId::from("work-order");
    let provider_id = ProviderId::from("work-order");
    let runtime = Runtime::new_with_tools(
        Store::open(scratch.path().join("store.sqlite")).unwrap(),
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
            adapter: provider.clone(),
        }],
        vec![ToolRegistration::project_list_active_work(project)],
        None,
    )
    .unwrap();
    runtime
        .create_project(
            CommandId::new(),
            project,
            "Work".into(),
            scratch.path().into(),
        )
        .await
        .unwrap();
    runtime
        .create_seat(
            CommandId::new(),
            project,
            worker,
            "Worker".into(),
            "worker".into(),
        )
        .await
        .unwrap();
    for (task, title) in [(first, "first"), (second, "second"), (third, "third")] {
        runtime
            .create_task(CommandId::new(), project, task, title.into(), worker)
            .await
            .unwrap();
    }
    let message = || {
        Message::new(
            MessageId::new(),
            Role::User,
            vec![ContentBlock::Text {
                text: "Order the work".into(),
            }],
        )
    };
    runtime
        .send_to_seat(DeliverSeatMessageInput {
            command_id: CommandId::new(),
            seat: runtime.hull_seat_id(),
            message: message(),
            execution: SeatMessageExecution {
                run: RunId::new(),
                work: None,
                route: route.clone(),
                max_output_tokens: Some(128),
            },
        })
        .await
        .unwrap()
        .wait_for_completion()
        .await
        .unwrap();
    runtime
        .generate(
            worker,
            SeatMessageExecution {
                run: RunId::new(),
                work: Some((Scope::new(project, None, None).unwrap(), third)),
                route,
                max_output_tokens: Some(128),
            },
            vec![message()],
            None,
        )
        .await
        .unwrap();
    let page = runtime.project_work_page(project, None, 10).await.unwrap();
    assert_eq!(
        page.items.iter().map(|item| item.task).collect::<Vec<_>>(),
        [third, second, first]
    );
    let outcomes = provider.requests(|requests| {
        requests
            .iter()
            .flat_map(|request| request.messages.iter())
            .flat_map(Message::content)
            .filter_map(|block| match block {
                ContentBlock::ToolResult(result) => Some(result.outcome().clone()),
                _ => None,
            })
            .collect::<Vec<_>>()
    });
    assert!(outcomes.iter().any(
        |outcome| matches!(outcome, ToolOutcome::Error { code, .. } if code == "revision_conflict")
    ));
    assert!(
        outcomes
            .iter()
            .filter(|outcome| matches!(outcome, ToolOutcome::Success { .. }))
            .count()
            >= 4
    );
}
