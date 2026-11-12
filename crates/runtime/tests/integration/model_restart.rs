use std::sync::Arc;

use hull_core::{
    CommandId, ContentBlock, ContentHash, Message, MessageId, ProjectId, ProjectRelativePath, Role,
    RunId, Scope, SeatId, SeatModelRoute, SeatModelSelectionOutcome, SeatModelTarget,
    SourceRevision, TaskId,
};
use hull_providers::{ProviderEvent, ProviderId, Route, RouteId};
use hull_runtime::{
    DeliverSeatMessageInput, HostProviderRouteSettings, ProviderRegistration, Runtime,
    SeatMessageDelivery, SeatMessageExecution, ShutdownMode, ToolRegistration,
    testing::ScriptedProvider,
};
use hull_store::Store;
use tokio::sync::Notify;

fn open_runtime(root: &std::path::Path, provider: Arc<ScriptedProvider>) -> Runtime {
    let provider_id = ProviderId::from("scripted");
    let routes = ["route-a", "route-b"]
        .into_iter()
        .map(|id| {
            Route::new(
                RouteId::from(id),
                provider_id.clone(),
                "https://example.invalid",
                id,
                None,
            )
        })
        .collect();
    let runtime = Runtime::new_with_tools(
        Store::open(root.join("store.sqlite")).unwrap(),
        root.join("artifacts"),
        routes,
        vec![ProviderRegistration {
            id: provider_id,
            name: "scripted".into(),
            adapter: provider,
        }],
        vec![ToolRegistration::skill(root)],
        None,
    )
    .unwrap();
    runtime
        .set_initial_host_provider_route_settings(HostProviderRouteSettings {
            default_route: Some(RouteId::from("route-a")),
            route_source: Some(SourceRevision::new(
                ProjectRelativePath::new("routes.json").unwrap(),
                ContentHash::sha256(b"routes"),
            )),
            configured_routes: vec![RouteId::from("route-a"), RouteId::from("route-b")],
            ..HostProviderRouteSettings::default()
        })
        .unwrap();
    runtime
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "Exercise an admitted run, shutdown, and the rejected public generation together."
)]
async fn shutdown_rejects_new_seat_selected_generation_while_draining() {
    let root = tempfile::tempdir().unwrap();
    let started = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let provider = Arc::new(
        ScriptedProvider::new(vec![vec![Ok(ProviderEvent::Completed)]])
            .with_gate(started.clone(), release.clone()),
    );
    let runtime = open_runtime(root.path(), provider.clone());
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    runtime
        .create_project(
            CommandId::new(),
            project,
            "Shutdown".into(),
            root.path().to_path_buf(),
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
        .create_task(CommandId::new(), project, task, "Work".into(), seat)
        .await
        .unwrap();
    let worker = runtime.clone();
    let active_run = RunId::new();
    let active = tokio::spawn(async move {
        worker
            .generate_with_seat_model_selection(
                active_run,
                task,
                Scope::of_project(project),
                seat,
                vec![Message::new(
                    MessageId::new(),
                    Role::User,
                    vec![ContentBlock::Text {
                        text: "first".into(),
                    }],
                )],
                Some(32),
                None,
            )
            .await
    });
    tokio::time::timeout(std::time::Duration::from_secs(5), started.notified())
        .await
        .unwrap();
    let shutdown = runtime.shutdown(ShutdownMode::Drain);
    tokio::pin!(shutdown);
    assert!(futures_util::poll!(shutdown.as_mut()).is_pending());
    let rejected_run = RunId::new();
    let rejected = runtime
        .generate_with_seat_model_selection(
            rejected_run,
            task,
            Scope::of_project(project),
            seat,
            vec![Message::new(
                MessageId::new(),
                Role::User,
                vec![ContentBlock::Text {
                    text: "late".into(),
                }],
            )],
            Some(32),
            None,
        )
        .await;
    assert!(matches!(
        rejected,
        Err(hull_runtime::RuntimeError::ShuttingDown)
    ));
    release.notify_one();
    tokio::time::timeout(std::time::Duration::from_secs(5), active)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(5), shutdown)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(provider.request_count(), 1);
    let store = Store::open(root.path().join("store.sqlite")).unwrap();
    assert_eq!(
        store
            .run_record(Some(project), active_run)
            .unwrap()
            .unwrap()
            .state,
        hull_core::RunState::Completed
    );
    assert!(
        store
            .run_record(Some(project), rejected_run)
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "Follow an active turn and its queued successor through shutdown and Store reopen."
)]
async fn shutdown_drains_a_seat_message_queued_behind_an_active_turn() {
    let root = tempfile::tempdir().unwrap();
    let skill = root.path().join(".agents/skills/review/SKILL.md");
    std::fs::create_dir_all(skill.parent().unwrap()).unwrap();
    std::fs::write(
        &skill,
        "---\nname: review\ndescription: Review drain marker\n---\nReview instructions\n",
    )
    .unwrap();
    let started = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let provider = Arc::new(
        ScriptedProvider::new(vec![vec![Ok(ProviderEvent::Completed)]])
            .with_gate(started.clone(), release.clone()),
    );
    let runtime = open_runtime(root.path(), provider.clone());
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    runtime
        .create_project(
            CommandId::new(),
            project,
            "Queue".into(),
            root.path().to_path_buf(),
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
        .create_task(CommandId::new(), project, task, "Work".into(), seat)
        .await
        .unwrap();
    let active_run = RunId::new();
    let worker = runtime.clone();
    let active = tokio::spawn(async move {
        worker
            .generate_with_seat_model_selection(
                active_run,
                task,
                Scope::of_project(project),
                seat,
                vec![Message::new(
                    MessageId::new(),
                    Role::User,
                    vec![ContentBlock::Text {
                        text: "first".into(),
                    }],
                )],
                Some(32),
                None,
            )
            .await
    });
    tokio::time::timeout(std::time::Duration::from_secs(5), started.notified())
        .await
        .unwrap();
    let queued_run = RunId::new();
    let queued = runtime
        .send_to_seat(DeliverSeatMessageInput {
            command_id: CommandId::new(),
            seat,
            message: Message::new(
                MessageId::new(),
                Role::User,
                vec![ContentBlock::Text {
                    text: "queued".into(),
                }],
            ),
            execution: SeatMessageExecution {
                run: queued_run,
                work: Some((Scope::of_project(project), task)),
                route: RouteId::from("route-a"),
                max_output_tokens: None,
            },
        })
        .await
        .unwrap();
    let SeatMessageDelivery::Queued {
        started: queued_started,
        mut completion,
        ..
    } = queued
    else {
        panic!("message should queue behind active turn");
    };
    let shutdown = runtime.shutdown(ShutdownMode::Drain);
    tokio::pin!(shutdown);
    assert!(futures_util::poll!(shutdown.as_mut()).is_pending());
    release.notify_one();
    tokio::time::timeout(std::time::Duration::from_secs(5), active)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(5), queued_started)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    tokio::select! {
        _ = started.notified() => {},
        result = &mut completion => panic!("queued generation exited before provider gate: {result:?}"),
        _ = tokio::time::sleep(std::time::Duration::from_secs(5)) => panic!("queued generation did not reach provider gate"),
    }
    assert!(futures_util::poll!(shutdown.as_mut()).is_pending());
    release.notify_one();
    tokio::time::timeout(std::time::Duration::from_secs(5), completion)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(5), shutdown)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(provider.request_count(), 2);
    provider.requests(|requests| {
        let queued = requests.get(1).unwrap();
        assert!(queued.messages.iter().flat_map(Message::content).any(|block| {
            matches!(block, ContentBlock::Text { text } if text.contains("Review drain marker"))
        }));
    });
    let store = Store::open(root.path().join("store.sqlite")).unwrap();
    for run in [active_run, queued_run] {
        assert_eq!(
            store.run_record(Some(project), run).unwrap().unwrap().state,
            hull_core::RunState::Completed
        );
    }
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "One test follows the active turn, persisted selection and next admission."
)]
async fn model_changed_during_turn_survives_restart_before_next_turn() {
    let root = tempfile::tempdir().unwrap();
    let started = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let provider = Arc::new(
        ScriptedProvider::new(vec![vec![Ok(ProviderEvent::Completed)]])
            .with_gate(started.clone(), release.clone()),
    );
    let runtime = open_runtime(root.path(), provider);
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    runtime
        .create_project(
            CommandId::new(),
            project,
            "Model restart".into(),
            root.path().to_path_buf(),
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
        .create_task(CommandId::new(), project, task, "Work".into(), seat)
        .await
        .unwrap();
    let active_run = RunId::new();
    let active_runtime = runtime.clone();
    let scope = Scope::new(project, None, None).unwrap();
    let active = tokio::spawn(async move {
        active_runtime
            .generate_with_seat_model_selection(
                active_run,
                task,
                scope,
                seat,
                vec![Message::new(
                    MessageId::new(),
                    Role::User,
                    vec![ContentBlock::Text {
                        text: "First".into(),
                    }],
                )],
                Some(32),
                None,
            )
            .await
    });
    tokio::time::timeout(std::time::Duration::from_secs(5), started.notified())
        .await
        .unwrap();
    let target = SeatModelTarget::Explicit(SeatModelRoute::new("route-b").unwrap());
    let pending = runtime
        .request_seat_model_change(CommandId::new(), project, seat, 0, target.clone())
        .await
        .unwrap();
    assert_eq!(pending.current, SeatModelTarget::HostDefault);
    assert_eq!(pending.pending, Some(target.clone()));
    assert_eq!(pending.outcome, Some(SeatModelSelectionOutcome::Pending));
    assert_eq!(
        runtime
            .run_record(Some(project), active_run)
            .await
            .unwrap()
            .unwrap()
            .route_id,
        "route-a"
    );
    release.notify_one();
    active.await.unwrap().unwrap();
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    drop(runtime);

    let restarted = open_runtime(
        root.path(),
        Arc::new(ScriptedProvider::new(vec![vec![Ok(
            ProviderEvent::Completed,
        )]])),
    );
    let saved = restarted.seat_model_selection(project, seat).await.unwrap();
    assert_eq!(saved.selection.current, SeatModelTarget::HostDefault);
    assert_eq!(saved.selection.pending, Some(target.clone()));
    assert_eq!(
        saved.selection.outcome,
        Some(SeatModelSelectionOutcome::Pending)
    );
    let next_run = RunId::new();
    restarted
        .generate_with_seat_model_selection(
            next_run,
            task,
            Scope::new(project, None, None).unwrap(),
            seat,
            vec![Message::new(
                MessageId::new(),
                Role::User,
                vec![ContentBlock::Text {
                    text: "Second".into(),
                }],
            )],
            Some(32),
            None,
        )
        .await
        .unwrap();
    assert_eq!(
        restarted
            .run_record(Some(project), next_run)
            .await
            .unwrap()
            .unwrap()
            .route_id,
        "route-b"
    );
    let applied = restarted.seat_model_selection(project, seat).await.unwrap();
    assert_eq!(applied.selection.current, target);
    assert_eq!(applied.selection.pending, None);
    assert_eq!(
        applied.selection.outcome,
        Some(SeatModelSelectionOutcome::Applied)
    );
    restarted.shutdown(ShutdownMode::Drain).await.unwrap();
}
