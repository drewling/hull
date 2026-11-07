//! Open-plan nudge tests: continuation, reinjection and turn-limit behavior.
use super::*;

#[tokio::test]
async fn missing_seat_todo_plan_fails_closed_during_generation() {
    let root = tempfile::tempdir().unwrap();
    let provider = todo_provider(
        Vec::new(),
        Arc::new(std::sync::Mutex::new(Vec::new())),
        Arc::new(std::sync::Mutex::new(Vec::new())),
        None,
    );
    let (runtime, _) = todo_runtime(root.path(), provider);

    assert!(
        runtime
            .unfinished_todo_nudge(ProjectId::new(), SeatId::new())
            .await
            .is_err()
    );

    runtime.shutdown(crate::ShutdownMode::Drain).await.unwrap();
}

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
        RouteCapabilities {
            required: BTreeSet::from([Capability::Streaming]).into(),
            available: BTreeSet::from([Capability::Streaming, Capability::ToolCalls]).into(),
        },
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
    let route_source = SourceRevision::new(
        ProjectRelativePath::new("route.toml").unwrap(),
        ContentHash::sha256(b"todo route"),
    );
    runtime
        .submit(RuntimeCommand::Generate {
            command_id: CommandId::new(),
            run: RunId::new(),
            attempt: AttemptId::new(),
            task,
            scope: Scope::new(project, None, None).unwrap(),
            owner: seat,
            route: route_id,
            route_source,
            messages: vec![Message::new(
                MessageId::new(),
                Role::User,
                vec![ContentBlock::Text {
                    text: "Save this todo item".into(),
                }],
            )],
            effort: None,
            max_output_tokens: Some(32),
        })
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
    let seat_plan = {
        let outcomes = provider.observed_outcomes.lock().unwrap();
        outcomes
            .iter()
            .find_map(|outcome| match outcome {
                ToolOutcome::Success { content } => content.iter().find_map(|block| match block {
                    ContentBlock::Text { text } => {
                        serde_json::from_str::<hull_core::TodoPlan>(text).ok()
                    }
                    _ => None,
                }),
                _ => None,
            })
            .expect("the seat receives its saved plan through the todo tool result")
    };
    let plan = runtime
        .inner
        .store
        .lock()
        .unwrap()
        .as_ref()
        .unwrap()
        .get_seat_todo_plan(Actor::Seat(seat), &[], project, seat)
        .unwrap();
    assert_eq!(plan.revision, 1);
    assert_eq!(plan.items, vec![active_item.clone(), pending_item.clone()]);
    assert_eq!(
        seat_plan, plan,
        "seat and lead read the same saved projection"
    );
    drop(seat_plan);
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
async fn saved_todo_plan_is_reinjected_after_prior_conversation_history_is_replaced() {
    let (_root, runtime, project, seat, task, provider, active_item, pending_item) =
        run_unfinished_plan_fixture().await;
    let original_plan = runtime
        .seat_todo_plan_for_user(
            &DecisionReadContext::for_local_user(vec![project]).unwrap(),
            project,
            seat,
        )
        .await
        .unwrap();
    assert_eq!(original_plan.revision, 1);
    assert_eq!(
        original_plan.items,
        vec![active_item.clone(), pending_item.clone()]
    );

    // A new generation starts from replacement history, standing in for history removed by
    // compaction. The durable plan must be rehydrated independently from Store.
    let fresh_user_message = "Continue after compacted history";
    generate_todo_run_with_message(
        &runtime,
        RouteId::from("todo-test-route"),
        project,
        seat,
        task,
        RunId::new(),
        fresh_user_message,
    )
    .await
    .unwrap();

    let requests = provider.observed_messages.lock().unwrap().clone();
    let fresh_request = requests.last().expect("fresh generation reaches provider");
    let user_messages = fresh_request
        .iter()
        .filter(|(role, _)| *role == Role::User)
        .collect::<Vec<_>>();
    assert_eq!(user_messages.len(), 1);
    assert_eq!(user_messages[0].1, vec![fresh_user_message.to_owned()]);
    assert!(
        !fresh_request.iter().any(|(_, blocks)| blocks
            .iter()
            .any(|text| text.contains("Save this todo item"))),
        "the previous conversation history was replaced"
    );
    assert_unfinished_plan_nudge(
        std::slice::from_ref(fresh_request),
        &active_item.title,
        &pending_item.title,
        fresh_user_message,
    );
    let nudge_text = fresh_request
        .iter()
        .filter(|(role, _)| *role == Role::System)
        .flat_map(|(_, blocks)| blocks)
        .find(|text| text.contains(&active_item.title))
        .expect("the saved plan is rehydrated as system context");
    assert!(nudge_text.contains("- active [id="));
    assert!(nudge_text.contains("- pending [id="));

    let retained_plan = runtime
        .seat_todo_plan_for_user(
            &DecisionReadContext::for_local_user(vec![project]).unwrap(),
            project,
            seat,
        )
        .await
        .unwrap();
    assert_eq!(retained_plan, original_plan);
    runtime.shutdown(crate::ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn open_todo_nudge_includes_the_saved_blocker_reason() {
    let blocker = "Waiting for repository access";
    let (_root, runtime, project, seat, _task, provider, active_item, pending_item) =
        run_plan_fixture(false, Some(blocker.to_owned())).await;

    let messages = provider.observed_messages.lock().unwrap().clone();
    assert_unfinished_plan_nudge(
        &messages,
        &active_item.title,
        &pending_item.title,
        "Save this todo item",
    );
    let nudge = messages
        .iter()
        .flat_map(|request| request.iter())
        .find_map(|(role, blocks)| {
            (*role == Role::System)
                .then(|| blocks.iter().find(|text| text.contains(&active_item.title)))
                .flatten()
        })
        .expect("the saved-plan nudge is included in provider context");
    assert!(nudge.contains(blocker));
    let saved_plan = runtime
        .seat_todo_plan_for_user(
            &DecisionReadContext::for_local_user(vec![project]).unwrap(),
            project,
            seat,
        )
        .await
        .unwrap();
    assert_eq!(
        saved_plan.items[0].blocked_reason.as_deref(),
        Some(blocker),
        "the reason shown to the provider is the persisted plan reason"
    );

    runtime.shutdown(crate::ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn held_human_control_prevents_an_open_todo_nudge_dispatch() {
    let (_root, runtime, project, seat, task, provider, _active_item, _pending_item) =
        run_unfinished_plan_fixture().await;
    let calls_before_hold = provider.calls.load(Ordering::SeqCst);
    let messages_before_hold = provider.observed_messages.lock().unwrap().clone();
    let holder = "todo-nudge-human-control".to_owned();
    let expiry =
        hull_core::Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::seconds(300));
    let owner = runtime
        .acquire_owner(project, seat, holder.clone(), expiry)
        .await
        .unwrap();
    runtime
        .set_human_control_lease(
            CommandId::new(),
            project,
            seat,
            0,
            Some(crate::HumanControlLease {
                project,
                seat,
                generation: owner.fence.generation,
                control_revision: 1,
                expires_at: expiry,
            }),
        )
        .await
        .unwrap();
    runtime
        .release_owner(project, owner.fence, holder)
        .await
        .unwrap();

    let result = generate_todo_run(
        &runtime,
        RouteId::from("todo-test-route"),
        project,
        seat,
        task,
        RunId::new(),
    )
    .await;
    assert!(matches!(
        result,
        Err(RuntimeError::Store(StoreError::HumanControlActive))
    ));
    assert_eq!(provider.calls.load(Ordering::SeqCst), calls_before_hold);
    assert_eq!(
        *provider.observed_messages.lock().unwrap(),
        messages_before_hold,
        "held control must prevent a follow-up request carrying the todo nudge"
    );

    runtime.shutdown(crate::ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn nudged_plan_finishes_and_cli_transcript_shows_saved_progress() {
    let (root, runtime, project, seat, _task, provider, active_item, pending_item) =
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
                            && text.to_ascii_lowercase().contains("continue")
                            && text.to_ascii_lowercase().contains("blocker")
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
        1,
        "the earlier nudge stays in conversation history but is not added again after completion"
    );

    let context = DecisionReadContext::for_local_user(vec![project]).unwrap();
    let plan = runtime
        .seat_todo_plan_for_user(&context, project, seat)
        .await
        .unwrap();
    assert_eq!(plan.revision, 2);
    assert!(
        plan.items
            .iter()
            .all(|item| item.status == TodoStatus::Completed)
    );

    let transcript = crate::cli::execute(
        &runtime,
        project,
        root.path(),
        &crate::cli::CliCommand::SeatTranscript {
            seat: seat.to_string(),
            cursor: None,
        },
    )
    .await
    .unwrap();
    let transcript = serde_json::to_string(&transcript).unwrap();
    assert!(transcript.contains(&active_item.title));
    assert!(transcript.contains(&pending_item.title));
    assert!(transcript.contains("completed"));
    assert!(transcript.contains("todo saved"));

    runtime.shutdown(crate::ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn finished_todo_plan_does_not_receive_an_open_todos_nudge() {
    assert_terminal_plan_does_not_nudge(TodoStatus::Completed).await;
}

#[tokio::test]
async fn cancelled_todo_plan_does_not_receive_an_open_todos_nudge() {
    assert_terminal_plan_does_not_nudge(TodoStatus::Cancelled).await;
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
            .seat_todo_plan_for_user(&context, project, seat)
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
    runtime
        .submit(RuntimeCommand::Cancel {
            command_id: CommandId::new(),
            run,
        })
        .await
        .unwrap();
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
