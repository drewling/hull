use hull_core::{
    CommandId, ContentBlock, ExecutionState, Message, MessageId, ProjectId, Role, RunId, Scope,
    SeatId, SeatModelRoute, SeatModelTarget, TaskId, TodoItem, TodoItemId, TodoStatus,
};
use hull_providers::{ProviderId, Route, RouteId};
use hull_runtime::{
    DecisionReadContext, DeliverSeatMessageInput, HostProviderRouteSettings, PromptContextOptions,
    ProviderRegistration, Runtime, SeatMessageDelivery, SeatMessageExecution, ShutdownMode,
    ToolRegistration,
    testing::{ScriptedProvider, text_turn, tool_calls_turn},
};
use hull_store::Store;
use std::{path::Path, sync::Arc};

fn open_runtime(root: &Path, project: ProjectId, provider: Arc<ScriptedProvider>) -> Runtime {
    let provider_id = ProviderId::from("idle-restart");
    let routes = ["route-a", "route-b"]
        .into_iter()
        .map(|route| {
            Route::new(
                RouteId::from(route),
                provider_id.clone(),
                "https://example.invalid",
                route,
                None,
            )
        })
        .collect();
    let runtime = Runtime::new_with_tools(
        Store::open(root.join("hull.sqlite")).unwrap(),
        root.join("artifacts"),
        routes,
        vec![ProviderRegistration {
            id: provider_id,
            name: "Scripted".into(),
            adapter: provider,
        }],
        vec![ToolRegistration::project_set_working_directory(
            project, root,
        )],
        None,
    )
    .unwrap();
    runtime
        .set_initial_host_provider_route_settings(HostProviderRouteSettings {
            default_route: Some(RouteId::from("route-a")),
            configured_routes: vec![RouteId::from("route-a"), RouteId::from("route-b")],
            ..HostProviderRouteSettings::default()
        })
        .unwrap();
    runtime
}

async fn send(runtime: &Runtime, target: (ProjectId, SeatId, TaskId), run: RunId, text: &str) {
    let (project, seat, task) = target;
    let result = runtime
        .send_to_seat(DeliverSeatMessageInput {
            command_id: CommandId::new(),
            seat,
            message: Message::new(
                MessageId::new(),
                Role::User,
                vec![ContentBlock::Text { text: text.into() }],
            ),
            execution: SeatMessageExecution {
                run,
                work: Some((Scope::of_project(project), task)),
                route: RouteId::from("route-a"),
                max_output_tokens: Some(256),
            },
        })
        .await
        .unwrap();
    assert!(matches!(
        &result,
        SeatMessageDelivery::Submitted { run: submitted, .. } if *submitted == run
    ));
    result.wait_for_completion().await.unwrap();
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "Exercises one seat's persisted state through a completed turn, Runtime reopen, and a new message."
)]
async fn idle_seat_wakes_after_restart_with_saved_context_and_route() {
    let root = tempfile::tempdir().unwrap();
    std::fs::create_dir(root.path().join("work")).unwrap();
    std::fs::write(
        root.path().join("AGENTS.md"),
        "Root instruction: keep the cobalt marker.",
    )
    .unwrap();
    std::fs::write(
        root.path().join("work/AGENTS.md"),
        "Working directory instruction: preserve the amber marker.",
    )
    .unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let item = TodoItem {
        id: TodoItemId::new(),
        title: "Preserve the saved plan".into(),
        status: TodoStatus::InProgress,
        blocked_reason: None,
    };
    let provider = Arc::new(ScriptedProvider::new(vec![
        tool_calls_turn(&[
            (
                "set-cwd",
                "project.set_working_directory",
                serde_json::json!({"path":"work", "expected_revision":0}),
            ),
            (
                "save-plan",
                "todo",
                serde_json::json!({"action":"replace", "expected_revision":0, "items":[item.clone()]}),
            ),
        ]),
        text_turn("First turn completed."),
    ]));
    let runtime = open_runtime(root.path(), project, provider);
    runtime
        .create_project(
            CommandId::new(),
            project,
            "Idle restart".into(),
            root.path().to_owned(),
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
        .create_task(
            CommandId::new(),
            project,
            task,
            "Continue the work".into(),
            seat,
        )
        .await
        .unwrap();
    runtime
        .request_seat_model_change(
            CommandId::new(),
            project,
            seat,
            0,
            SeatModelTarget::Explicit(SeatModelRoute::new("route-b").unwrap()),
        )
        .await
        .unwrap();
    let original_run = RunId::new();
    send(
        &runtime,
        (project, seat, task),
        original_run,
        "Remember the first turn.",
    )
    .await;
    let context = DecisionReadContext::for_local_user(vec![project]).unwrap();
    let before = runtime
        .seat_todo_plan_for_user(&context, project, seat)
        .await
        .unwrap();
    assert_eq!(before.items, vec![item]);
    let snapshot = runtime.seat_view_snapshot(project, 10).await.unwrap();
    assert_eq!(snapshot.seats[0].execution, ExecutionState::Idle);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    drop(runtime);

    let resumed_provider = Arc::new(ScriptedProvider::new(vec![text_turn(
        "Resumed after restart.",
    )]));
    let reopened = open_runtime(root.path(), project, resumed_provider.clone());
    assert_eq!(
        reopened
            .seat_todo_plan_for_user(&context, project, seat)
            .await
            .unwrap(),
        before
    );
    let history = reopened
        .transcript_content_page(Some(project), original_run, None, 100, 1_000_000)
        .await
        .unwrap();
    assert!(format!("{:?}", history.blocks).contains("First turn completed."));
    let prompt = reopened
        .prompt_context(project, seat, PromptContextOptions::default())
        .await
        .unwrap();
    assert!(prompt.combined_prompt.contains("cobalt marker"));
    assert!(prompt.combined_prompt.contains("amber marker"));
    assert!(
        prompt.combined_prompt.contains(
            &root
                .path()
                .join("work")
                .canonicalize()
                .unwrap()
                .display()
                .to_string()
        )
    );
    let resumed_run = RunId::new();
    send(
        &reopened,
        (project, seat, task),
        resumed_run,
        "Continue after restart.",
    )
    .await;
    let record = reopened
        .run_record(Some(project), resumed_run)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(record.route_id, "route-b");
    resumed_provider.requests(|requests| {
        let messages = format!("{:?}", requests[0].messages);
        assert!(messages.contains("cobalt marker"), "{messages}");
        assert!(messages.contains("amber marker"), "{messages}");
        assert!(messages.contains("Preserve the saved plan"), "{messages}");
        assert!(messages.contains("Remember the first turn."), "{messages}");
        assert!(messages.contains("First turn completed."), "{messages}");
    });
    assert_eq!(
        reopened
            .seat_view_snapshot(project, 10)
            .await
            .unwrap()
            .seats[0]
            .execution,
        ExecutionState::Idle
    );
    reopened.shutdown(ShutdownMode::Drain).await.unwrap();
}
