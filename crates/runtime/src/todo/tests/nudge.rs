//! Open-plan nudge tests: continuation, reinjection and turn-limit behavior.
use super::*;

async fn run_unfinished_plan_fixture() -> (
    tempfile::TempDir,
    Runtime,
    ProjectId,
    SeatId,
    TaskId,
    Arc<TodoToolProvider>,
    TodoItem,
    TodoItem,
) {
    run_plan_fixture(false, None).await
}

async fn run_plan_fixture(
    finish_after_nudge: bool,
    active_blocked_reason: Option<String>,
) -> (
    tempfile::TempDir,
    Runtime,
    ProjectId,
    SeatId,
    TaskId,
    Arc<TodoToolProvider>,
    TodoItem,
    TodoItem,
) {
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path().join("store.sqlite")).unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let active_item = TodoItem {
        id: hull_core::TodoItemId::new(),
        title: "Persist the active step".into(),
        status: TodoStatus::InProgress,
        blocked_reason: active_blocked_reason,
    };
    let pending_item = TodoItem {
        id: hull_core::TodoItemId::new(),
        title: "Verify the remaining step".into(),
        status: TodoStatus::Pending,
        blocked_reason: None,
    };
    let route_id = RouteId::from("todo-test-route");
    let provider_id = ProviderId::from("todo-test-provider");
    let route = Route::new(
        route_id.clone(),
        provider_id.clone(),
        "https://example.invalid",
        "fixture-model",
        None,
    );
    let mut provider = todo_provider(
        vec![active_item.clone(), pending_item.clone()],
        Arc::new(std::sync::Mutex::new(Vec::new())),
        Arc::new(std::sync::Mutex::new(Vec::new())),
        None,
    );
    Arc::get_mut(&mut provider)
        .expect("the new provider has no other owners")
        .finish_after_nudge = finish_after_nudge;
    let runtime = Runtime::new(
        store,
        root.path().join("artifacts"),
        vec![route],
        vec![ProviderRegistration {
            id: provider_id,
            name: "Todo test provider".into(),
            adapter: provider.clone(),
        }],
    )
    .unwrap();
    create_todo_work(&runtime, project, seat, task).await;
    runtime
        .generate(
            seat,
            crate::SeatMessageExecution {
                run: RunId::new(),
                work: Some((Scope::new(project, None, None).unwrap(), task)),
                route: route_id,
                max_output_tokens: Some(32),
            },
            vec![Message::new(
                MessageId::new(),
                Role::User,
                vec![ContentBlock::Text {
                    text: "Save this todo item".into(),
                }],
            )],
            None,
        )
        .await
        .unwrap();
    (
        root,
        runtime,
        project,
        seat,
        task,
        provider,
        active_item,
        pending_item,
    )
}

#[tokio::test]
async fn unfinished_todo_plan_is_nudged_as_harness_context_before_generation_finishes() {
    let (_root, runtime, project, seat, _task, provider, active_item, pending_item) =
        run_unfinished_plan_fixture().await;
    assert!(provider.calls.load(Ordering::SeqCst) >= 2);
    let receipt = {
        let outcomes = provider.observed_outcomes.lock().unwrap();
        outcomes
            .iter()
            .find_map(|outcome| match outcome {
                ToolOutcome::Success { content } => content.iter().find_map(|block| match block {
                    ContentBlock::Text { text } => {
                        serde_json::from_str::<serde_json::Value>(text).ok()
                    }
                    _ => None,
                }),
                _ => None,
            })
            .expect("the seat receives a bounded saved-plan receipt")
    };
    assert_eq!(receipt["saved"], true);
    assert_eq!(receipt["revision"], 1);
    assert_eq!(receipt["total_items"], 2);
    assert!(receipt.get("items").is_none());
    let plan = runtime
        .inner
        .store
        .lock()
        .unwrap()
        .as_ref()
        .unwrap()
        .get_seat_todo_plan(Actor::Seat(seat), &[], Some(project), seat)
        .unwrap();
    assert_eq!(plan.revision, 1);
    assert_eq!(plan.items, vec![active_item.clone(), pending_item.clone()]);
    assert_eq!(receipt["revision"], plan.revision);
    assert_eq!(receipt["total_items"], plan.items.len());
    drop(receipt);
    assert_host_read_is_project_scoped(&runtime, project, seat, &plan).await;

    let messages = provider.observed_messages.lock().unwrap().clone();
    assert_unfinished_plan_nudge(
        &messages,
        &active_item.title,
        &pending_item.title,
        "Save this todo item",
    );
    runtime.shutdown(crate::ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn nudged_plan_finishes_and_cli_transcript_shows_saved_progress() {
    let (_root, runtime, project, seat, _task, provider, active_item, pending_item) =
        run_plan_fixture(true, None).await;
    assert_eq!(provider.calls.load(Ordering::SeqCst), 3);

    let requests = provider.observed_messages.lock().unwrap().clone();
    let nudge_count = |request: &[(Role, Vec<String>)]| {
        request
            .iter()
            .filter(|(role, blocks)| {
                *role == Role::System
                    && blocks.iter().any(|text| {
                        text.contains(&active_item.title)
                            && text.contains(&pending_item.title)
                            && text.to_ascii_lowercase().contains("current request")
                    })
            })
            .count()
    };
    assert_eq!(
        nudge_count(&requests[0]),
        0,
        "the plan is created on the first call"
    );
    assert_eq!(nudge_count(&requests[1]), 1, "the open plan gets one nudge");
    assert_eq!(
        nudge_count(&requests[2]),
        0,
        "a plan finished mid-run no longer reaches the model"
    );

    let context = DecisionReadContext::for_local_user(vec![project]).unwrap();
    let plan = runtime
        .seat_todo_plan_page_for_user(&context, Some(project), seat, None)
        .await
        .unwrap();
    assert_eq!(plan.revision, 2);
    assert!(
        plan.items
            .iter()
            .all(|item| item.status == TodoStatus::Completed)
    );

    runtime.shutdown(crate::ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn restarting_a_runtime_with_an_open_todo_plan_does_not_repeat_a_wake() {
    let root = tempfile::tempdir().unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let item = TodoItem {
        id: hull_core::TodoItemId::new(),
        title: "Resume the saved step".into(),
        status: TodoStatus::InProgress,
        blocked_reason: None,
    };
    let outcomes = Arc::new(std::sync::Mutex::new(Vec::new()));
    let messages = Arc::new(std::sync::Mutex::new(Vec::new()));
    let provider = todo_provider(vec![item.clone()], outcomes, messages, None);
    let (runtime, route) = todo_runtime(root.path(), provider.clone());
    create_todo_work(&runtime, project, seat, task).await;
    generate_todo_run(&runtime, route, project, seat, task, RunId::new())
        .await
        .unwrap();
    runtime.shutdown(crate::ShutdownMode::Drain).await.unwrap();

    let restarted_provider = todo_provider(
        Vec::new(),
        Arc::new(std::sync::Mutex::new(Vec::new())),
        Arc::new(std::sync::Mutex::new(Vec::new())),
        None,
    );
    let (restarted, _) = todo_runtime(root.path(), restarted_provider.clone());
    let context = DecisionReadContext::for_local_user(vec![project]).unwrap();
    assert_eq!(
        restarted
            .seat_todo_plan_page_for_user(&context, Some(project), seat, None)
            .await
            .unwrap()
            .items,
        vec![item]
    );
    restarted
        .shutdown(crate::ShutdownMode::Drain)
        .await
        .unwrap();
    assert_eq!(
        restarted_provider.calls.load(Ordering::SeqCst),
        0,
        "opening a saved plan must not initiate a repeated model wake"
    );
}

#[tokio::test]
async fn cancellation_stops_open_todo_continuation_without_a_later_provider_call() {
    let root = tempfile::tempdir().unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let run = RunId::new();
    let started = Arc::new(tokio::sync::Notify::new());
    let outcomes = Arc::new(std::sync::Mutex::new(Vec::new()));
    let messages = Arc::new(std::sync::Mutex::new(Vec::new()));
    let provider = todo_provider(
        vec![TodoItem {
            id: hull_core::TodoItemId::new(),
            title: "Keep working until cancelled".into(),
            status: TodoStatus::InProgress,
            blocked_reason: None,
        }],
        outcomes,
        messages.clone(),
        Some(started.clone()),
    );
    let (runtime, route) = todo_runtime(root.path(), provider.clone());
    create_todo_work(&runtime, project, seat, task).await;
    let generation = {
        let runtime = runtime.clone();
        tokio::spawn(
            async move { generate_todo_run(&runtime, route, project, seat, task, run).await },
        )
    };
    started.notified().await;
    let calls_at_cancel = provider.calls.load(Ordering::SeqCst);
    let requests_at_cancel = messages.lock().unwrap().clone();
    assert_eq!(
        calls_at_cancel, 2,
        "the follow-up request is already in flight"
    );
    assert!(has_nudge_for_titles(
        &requests_at_cancel,
        &["Keep working until cancelled"]
    ));
    runtime.cancel(run).await.unwrap();
    assert!(matches!(
        generation.await.unwrap(),
        Err(RuntimeError::Provider(ProviderError::Cancelled))
    ));
    assert_eq!(provider.calls.load(Ordering::SeqCst), calls_at_cancel);
    assert!(
        *messages.lock().unwrap() == requests_at_cancel,
        "cancellation must not dispatch a later provider request or nudge"
    );
    runtime.shutdown(crate::ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn open_todo_nudge_cannot_exceed_the_seat_turn_limit() {
    let root = tempfile::tempdir().unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let outcomes = Arc::new(std::sync::Mutex::new(Vec::new()));
    let messages = Arc::new(std::sync::Mutex::new(Vec::new()));
    let provider = todo_provider(
        vec![TodoItem {
            id: hull_core::TodoItemId::new(),
            title: "Continue only within budget".into(),
            status: TodoStatus::InProgress,
            blocked_reason: None,
        }],
        outcomes,
        messages.clone(),
        None,
    );
    let (runtime, route) = todo_runtime(root.path(), provider.clone());
    create_todo_work(&runtime, project, seat, task).await;
    runtime
        .set_seat_turn_limit(seat, SeatTurnLimit::Limited(1))
        .await
        .unwrap();
    assert!(matches!(
        generate_todo_run(&runtime, route, project, seat, task, RunId::new()).await,
        Err(RuntimeError::ToolRoundLimit)
    ));
    assert_eq!(provider.calls.load(Ordering::SeqCst), 2);
    assert!(
        !has_nudge_for_titles(&messages.lock().unwrap(), &["Continue only within budget"]),
        "the nudge cannot trigger another model call beyond the configured turn limit"
    );
    runtime.shutdown(crate::ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn each_tool_round_request_extends_the_previous_one_while_a_plan_is_open() {
    use crate::testing::{ScriptedProvider, text_turn, tool_turn};
    let root = tempfile::tempdir().unwrap();
    let route_id = RouteId::from("todo-test-route");
    let provider_id = ProviderId::from("todo-test-provider");
    let items = vec![TodoItem {
        id: hull_core::TodoItemId::new(),
        title: "Keep the cached prefix".into(),
        status: TodoStatus::InProgress,
        blocked_reason: None,
    }];
    let provider = Arc::new(ScriptedProvider::new(vec![
        tool_turn(
            "todo-save",
            TOOL_NAME,
            json!({"action": "replace", "expected_revision": 0, "items": items}),
        ),
        tool_turn("todo-read", TOOL_NAME, json!({"action": "read"})),
        tool_turn("todo-read-2", TOOL_NAME, json!({"action": "read"})),
        text_turn("done"),
    ]));
    let runtime = Runtime::new(
        Store::open(root.path().join("store.sqlite")).unwrap(),
        root.path().join("artifacts"),
        vec![Route::new(
            route_id.clone(),
            provider_id.clone(),
            "https://example.invalid",
            "fixture-model",
            None,
        )],
        vec![ProviderRegistration {
            id: provider_id,
            name: "Todo test provider".into(),
            adapter: provider.clone(),
        }],
    )
    .unwrap();
    let (project, seat, task) = (ProjectId::new(), SeatId::new(), TaskId::new());
    create_todo_work(&runtime, project, seat, task).await;
    runtime
        .generate(
            seat,
            crate::SeatMessageExecution {
                run: RunId::new(),
                work: Some((Scope::new(project, None, None).unwrap(), task)),
                route: route_id,
                max_output_tokens: Some(32),
            },
            vec![Message::new(
                MessageId::new(),
                Role::User,
                vec![ContentBlock::Text {
                    text: "Work the plan".into(),
                }],
            )],
            None,
        )
        .await
        .unwrap();

    // Message ids are not sent to providers, so compare what goes on the wire.
    let wire = |messages: &[Message]| {
        messages
            .iter()
            .map(|message| (message.role(), message.content().to_vec()))
            .collect::<Vec<_>>()
    };
    provider.requests(|requests| {
        assert_eq!(requests.len(), 4);
        for pair in requests.windows(2) {
            let (previous, next) = (wire(&pair[0].messages), wire(&pair[1].messages));
            assert!(
                next.starts_with(&previous),
                "a tool round must extend the previous request"
            );
            assert_eq!(pair[0].tools, pair[1].tools);
        }
        let nudges = requests[3]
            .messages
            .iter()
            .filter(|message| crate::todo_nudge::is_saved_plan_nudge(message))
            .count();
        assert_eq!(nudges, 1, "the open plan is still nudged on the last round");
    });
    runtime.shutdown(crate::ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn an_unreadable_saved_plan_does_not_stop_an_unrelated_reply() {
    use crate::testing::{ScriptedProvider, text_turn};
    let root = tempfile::tempdir().unwrap();
    let route_id = RouteId::from("todo-test-route");
    let provider_id = ProviderId::from("todo-test-provider");
    let provider = Arc::new(ScriptedProvider::new(vec![text_turn("hello")]));
    let runtime = Runtime::new(
        Store::open(root.path().join("store.sqlite")).unwrap(),
        root.path().join("artifacts"),
        vec![Route::new(
            route_id.clone(),
            provider_id.clone(),
            "https://example.invalid",
            "fixture-model",
            None,
        )],
        vec![ProviderRegistration {
            id: provider_id,
            name: "Todo test provider".into(),
            adapter: provider.clone(),
        }],
    )
    .unwrap();
    let (project, seat, task) = (ProjectId::new(), SeatId::new(), TaskId::new());
    create_todo_work(&runtime, project, seat, task).await;
    rusqlite::Connection::open(root.path().join("store.sqlite"))
        .unwrap()
        .execute("UPDATE seats SET todo_items_json='not json'", [])
        .unwrap();
    runtime
        .generate(
            seat,
            crate::SeatMessageExecution {
                run: RunId::new(),
                work: Some((Scope::new(project, None, None).unwrap(), task)),
                route: route_id,
                max_output_tokens: Some(32),
            },
            vec![Message::new(
                MessageId::new(),
                Role::User,
                vec![ContentBlock::Text {
                    text: "Say hello".into(),
                }],
            )],
            None,
        )
        .await
        .unwrap();
    provider.requests(|requests| assert_eq!(requests.len(), 1));
    runtime.shutdown(crate::ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn saving_a_todo_plan_announces_a_todo_change() {
    let root = tempfile::tempdir().unwrap();
    let item = TodoItem {
        id: hull_core::TodoItemId::new(),
        title: "Persist the step".into(),
        status: TodoStatus::Completed,
        blocked_reason: None,
    };
    let provider = todo_provider(
        vec![item],
        Arc::new(std::sync::Mutex::new(Vec::new())),
        Arc::new(std::sync::Mutex::new(Vec::new())),
        None,
    );
    let (runtime, route) = todo_runtime(root.path(), provider);
    let (project, seat, task) = (ProjectId::new(), SeatId::new(), TaskId::new());
    create_todo_work(&runtime, project, seat, task).await;
    let mut changes = runtime.subscribe_changes();
    generate_todo_run(&runtime, route, project, seat, task, RunId::new())
        .await
        .unwrap();
    let mut saved = false;
    while let Ok(change) = changes.try_recv() {
        if let crate::RuntimeChange::Todo { project: changed } = change {
            assert_eq!(changed, Some(project));
            saved = true;
        }
    }
    assert!(saved, "the saved plan is announced");
    runtime.shutdown(crate::ShutdownMode::Drain).await.unwrap();
}
