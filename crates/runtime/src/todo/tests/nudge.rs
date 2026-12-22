//! Open-plan nudge tests: continuation and reinjection.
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
    run_plan_fixture(None).await
}

/// One run saves the plan, then the next starts with it unfinished and completes it.
async fn run_plan_fixture(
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
        .finish_on_call = Some(2);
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
    generate_todo_run(&runtime, route_id, project, seat, task, RunId::new())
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
    let (_root, runtime, project, seat, task, provider, active_item, pending_item) =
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
    assert_eq!(
        plan.items
            .iter()
            .map(|item| (&item.title, item.status, &item.blocked_reason))
            .collect::<Vec<_>>(),
        vec![
            (
                &active_item.title,
                active_item.status,
                &active_item.blocked_reason
            ),
            (
                &pending_item.title,
                pending_item.status,
                &pending_item.blocked_reason
            ),
        ]
    );
    assert_eq!(receipt["revision"], plan.revision);
    assert_eq!(receipt["total_items"], plan.items.len());
    drop(receipt);
    assert_host_read_is_project_scoped(&runtime, project, seat, &plan).await;

    generate_todo_run_with_message(
        &runtime,
        RouteId::from("todo-test-route"),
        project,
        seat,
        task,
        RunId::new(),
        "Finish the saved work",
    )
    .await
    .unwrap();
    let requests = provider.observed_messages.lock().unwrap().clone();
    let reminders = |request: &[(Role, Vec<String>)]| {
        request
            .iter()
            .filter(|(_, blocks)| {
                blocks.iter().any(|text| {
                    text.contains(&active_item.title)
                        && text.contains(&pending_item.title)
                        && text.contains("current request")
                })
            })
            .map(|(role, _)| *role)
            .collect::<Vec<_>>()
    };
    // The agent has just seen the plan it saved, so it gets no reminder of it.
    assert!(
        requests[..2]
            .iter()
            .all(|request| reminders(request).is_empty())
    );
    // The next run is reminded at the end, never as a system message, which providers move
    // above the conversation.
    assert_eq!(reminders(&requests[2]), [Role::User]);
    assert_eq!(
        reminders(&requests[2][requests[2].len() - 1..]),
        [Role::User]
    );
    // Saving the plan adds to the request and changes nothing already in it.
    for save in [0, 2] {
        assert_eq!(
            requests[save + 1][..requests[save].len()],
            requests[save][..]
        );
    }
    runtime.shutdown(crate::ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn blocked_plan_is_not_described_as_active_work() {
    let (_root, runtime, project, seat, task, provider, _active, _pending) =
        run_plan_fixture(Some("Waiting for access".into())).await;
    let route = RouteId::from("todo-test-route");
    generate_todo_run(&runtime, route, project, seat, task, RunId::new())
        .await
        .unwrap();
    assert!(
        provider
            .observed_messages
            .lock()
            .unwrap()
            .iter()
            .flatten()
            .flat_map(|(_, blocks)| blocks)
            .any(|text| { text.contains("blocked [id=") && text.contains("Waiting for access") })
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
    let restored = restarted
        .seat_todo_plan_page_for_user(&context, Some(project), seat, None)
        .await
        .unwrap()
        .items;
    assert_eq!(restored.len(), 1);
    assert_eq!(restored[0].title, item.title);
    assert_eq!(restored[0].status, item.status);
    assert_eq!(restored[0].blocked_reason, item.blocked_reason);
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
    runtime.cancel(run).await.unwrap();
    assert!(matches!(
        generation.await.unwrap(),
        Err(RuntimeError::Provider(ProviderError::Cancelled))
    ));
    assert_eq!(provider.calls.load(Ordering::SeqCst), calls_at_cancel);
    assert!(
        *messages.lock().unwrap() == requests_at_cancel,
        "cancellation must not dispatch a later provider request"
    );
    runtime.shutdown(crate::ShutdownMode::Drain).await.unwrap();
}
