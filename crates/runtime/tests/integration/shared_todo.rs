use std::sync::Arc;

use hull_core::{
    ContentBlock, Message, MessageId, ProjectId, Role, RunId, Scope, SeatId, TaskId, TodoItem,
    TodoItemId, TodoStatus, ToolOutcome,
};
use hull_providers::{ProviderId, Route, RouteId};
use hull_runtime::{
    DecisionReadContext, DeliverSeatMessageInput, ProviderRegistration, Runtime,
    SeatMessageExecution,
    testing::{ScriptedProvider, text_turn, tool_calls_turn},
};
use hull_store::Store;

#[tokio::test]
async fn large_plan_tool_saves_and_reads_the_complete_plan() {
    let scratch = tempfile::tempdir().unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    let items = oversized_plan_items();
    assert!(serde_json::to_vec(&items).unwrap().len() > 1_000_000);
    let expected_first = items[0].clone();
    let expected_last = items.last().unwrap().clone();
    let expected_count = items.len();
    let arguments = serde_json::json!({
        "action": "replace",
        "expected_revision": 0,
        "items": items,
    });
    let provider = Arc::new(ScriptedProvider::new(vec![
        tool_calls_turn(&[("oversized", "todo", arguments)]),
        text_turn("The plan was saved."),
    ]));
    let (runtime, route, task) =
        prepared_todo_runtime(&scratch, project, seat, provider.clone()).await;
    let context = DecisionReadContext::for_local_user(vec![project]).unwrap();
    let before = runtime
        .seat_todo_plan_page_for_user(&context, Some(project), seat, None)
        .await
        .unwrap();
    assert_eq!(before.revision, 0);
    runtime
        .generate(
            seat,
            SeatMessageExecution {
                run: RunId::new(),
                work: Some((Scope::new(project, None, None).unwrap(), task)),
                route,
                max_output_tokens: Some(128),
            },
            vec![Message::new(
                MessageId::new(),
                Role::User,
                vec![ContentBlock::Text {
                    text: "Save this plan".into(),
                }],
            )],
            None,
        )
        .await
        .unwrap();
    provider.requests(|requests| {
        assert!(requests[1].messages.iter().flat_map(Message::content).any(|block|
            matches!(block, ContentBlock::ToolResult(result) if matches!(result.outcome(), ToolOutcome::Success { .. }))));
    });
    let after = runtime
        .seat_todo_plan_page_for_user(&context, Some(project), seat, None)
        .await
        .unwrap();
    assert_eq!(after.revision, before.revision + 1);
    assert_eq!(after.total_items as usize, expected_count);
    assert_eq!(after.items.first(), Some(&expected_first));
    let mut cursor = after.next_cursor.unwrap();
    cursor.offset = (expected_count - hull_core::TODO_PLAN_PAGE_SIZE) as u64;
    let last = runtime
        .seat_todo_plan_page_for_user(&context, Some(project), seat, Some(cursor))
        .await
        .unwrap();
    assert_eq!(last.items.last(), Some(&expected_last));
    assert!(last.next_cursor.is_none());
    runtime
        .shutdown(hull_runtime::ShutdownMode::Drain)
        .await
        .unwrap();
}

fn oversized_plan_items() -> Vec<TodoItem> {
    (0..6_000)
        .map(|index| TodoItem {
            id: TodoItemId::new(),
            title: "x".repeat(100),
            status: if index == 0 {
                TodoStatus::InProgress
            } else {
                TodoStatus::Pending
            },
            blocked_reason: None,
        })
        .collect()
}

async fn prepared_todo_runtime(
    scratch: &tempfile::TempDir,
    project: ProjectId,
    seat: SeatId,
    provider: Arc<ScriptedProvider>,
) -> (Runtime, RouteId, TaskId) {
    let route = RouteId::from("oversized-todo");
    let provider_id = ProviderId::from("oversized-todo");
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
            adapter: provider,
        }],
        vec![],
        None,
    )
    .unwrap();
    runtime
        .create_project(project, "Plans".into(), scratch.path().into())
        .await
        .unwrap();
    runtime
        .create_seat(project, seat, "Worker".into(), "worker".into())
        .await
        .unwrap();
    let task = TaskId::new();
    runtime
        .create_task(project, task, "Plan work".into(), seat)
        .await
        .unwrap();
    (runtime, route, task)
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "One journey exercises shared plans across all three agent contexts."
)]
async fn hull_lead_and_worker_share_ordered_plans_with_revision_conflicts() {
    let scratch = tempfile::tempdir().unwrap();
    let project = ProjectId::new();
    let worker = SeatId::new();
    let store = Store::open(scratch.path().join("store.sqlite")).unwrap();
    let hull = store.hull_seat_id();
    let first = TodoItem {
        id: TodoItemId::new(),
        title: "First".into(),
        status: TodoStatus::InProgress,
        blocked_reason: None,
    };
    let second = TodoItem {
        id: TodoItemId::new(),
        title: "Second".into(),
        status: TodoStatus::Pending,
        blocked_reason: None,
    };
    let third = TodoItem {
        id: TodoItemId::new(),
        title: "Third".into(),
        status: TodoStatus::Pending,
        blocked_reason: None,
    };
    let mut edited = first.clone();
    edited.title = "First edited by lead".into();
    let host_item = TodoItem {
        id: TodoItemId::new(),
        title: "Hull plan".into(),
        status: TodoStatus::InProgress,
        blocked_reason: None,
    };
    let provider = Arc::new(ScriptedProvider::new(vec![
        tool_calls_turn(&[
            (
                "host-own",
                "todo",
                serde_json::json!({"action":"replace", "expected_revision":0, "items":[host_item]}),
            ),
            (
                "host-worker",
                "todo",
                serde_json::json!({"action":"replace", "seat_id":worker, "expected_revision":0, "items":[first,second]}),
            ),
        ]),
        text_turn("created"),
        tool_calls_turn(&[
            (
                "lead-read",
                "todo",
                serde_json::json!({"action":"read", "seat_id":worker}),
            ),
            (
                "lead-edit",
                "todo",
                serde_json::json!({"action":"replace", "seat_id":worker, "expected_revision":1, "items":[edited,second,third]}),
            ),
            (
                "lead-stale",
                "todo",
                serde_json::json!({"action":"replace", "seat_id":worker, "expected_revision":1, "items":[first]}),
            ),
        ]),
        text_turn("edited"),
        tool_calls_turn(&[
            ("worker-read", "todo", serde_json::json!({"action":"read"})),
            (
                "worker-order",
                "todo",
                serde_json::json!({"action":"replace", "expected_revision":2, "items":[third,edited,second]}),
            ),
            (
                "worker-edits-host",
                "todo",
                serde_json::json!({"action":"replace", "seat_id":hull, "expected_revision":1, "items":[{"id":host_item.id, "title":"Host plan updated by worker", "status":"in_progress"}]}),
            ),
        ]),
        text_turn("reordered"),
    ]));
    let route = RouteId::from("shared-todo");
    let provider_id = ProviderId::from("shared-todo");
    let runtime = Runtime::new_with_tools(
        store,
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
        vec![],
        None,
    )
    .unwrap();
    runtime
        .create_project(project, "Plans".into(), scratch.path().into())
        .await
        .unwrap();
    let lead = runtime
        .ensure_default_project_lead(project)
        .await
        .unwrap()
        .designation
        .seat
        .unwrap();
    runtime
        .create_seat(project, worker, "Worker".into(), "worker".into())
        .await
        .unwrap();
    let lead_task = TaskId::new();
    let worker_task = TaskId::new();
    for (seat, task) in [(lead, lead_task), (worker, worker_task)] {
        runtime
            .create_task(project, task, "Plan work".into(), seat)
            .await
            .unwrap();
    }
    let message = || {
        vec![Message::new(
            MessageId::new(),
            Role::User,
            vec![ContentBlock::Text {
                text: "Update the plan".into(),
            }],
        )]
    };
    runtime
        .send_to_seat_with_cancellation(
            DeliverSeatMessageInput {
                seat: runtime.hull_seat_id(),
                message: message().remove(0),
                execution: SeatMessageExecution {
                    run: RunId::new(),
                    work: None,
                    route: route.clone(),
                    max_output_tokens: Some(128),
                },
            },
            tokio_util::sync::CancellationToken::new(),
        )
        .await
        .unwrap()
        .wait_for_completion()
        .await
        .unwrap();
    for (seat, work) in [
        (
            lead,
            Some((Scope::new(project, None, None).unwrap(), lead_task)),
        ),
        (
            worker,
            Some((Scope::new(project, None, None).unwrap(), worker_task)),
        ),
    ] {
        runtime
            .generate(
                seat,
                SeatMessageExecution {
                    run: RunId::new(),
                    work,
                    route: route.clone(),
                    max_output_tokens: Some(128),
                },
                message(),
                None,
            )
            .await
            .unwrap();
    }
    let context = DecisionReadContext::for_local_user_including_host(vec![project]);
    let host = runtime
        .seat_todo_plan_page_for_user(&context, None, runtime.hull_seat_id(), None)
        .await
        .unwrap();
    assert_eq!(host.project, None);
    assert_eq!(host.revision, 2);
    assert_eq!(host.items[0].title, "Host plan updated by worker");
    let project_only = DecisionReadContext::for_local_user(vec![project]).unwrap();
    assert!(
        runtime
            .seat_todo_plan_page_for_user(&project_only, None, hull, None)
            .await
            .is_err()
    );
    assert!(
        runtime
            .seat_todo_plan_page_for_user(&context, None, worker, None)
            .await
            .is_err()
    );
    let plan = runtime
        .seat_todo_plan_page_for_user(&context, Some(project), worker, None)
        .await
        .unwrap();
    assert_eq!(plan.revision, 3);
    assert_eq!(
        plan.items
            .iter()
            .map(|item| item.title.as_str())
            .collect::<Vec<_>>(),
        ["Third", "First edited by lead", "Second"]
    );
    let saw_host_nudge = provider.requests(|requests| {
        requests.iter().any(|request| request.messages.iter().any(|message| {
            message.role() == Role::System && message.content().iter().any(|block| {
                matches!(block, ContentBlock::Text { text } if text.contains("saved work plan") && text.contains("Hull plan"))
            })
        }))
    });
    assert!(saw_host_nudge, "Host turns receive the saved-plan nudge");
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
            >= 7
    );
}
