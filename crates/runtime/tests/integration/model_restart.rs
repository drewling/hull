use std::sync::Arc;

use hull_core::{
    ContentBlock, Message, MessageId, ProjectId, Role, RunId, Scope, SeatId, SeatModelRoute, TaskId,
};
use hull_providers::{ProviderEvent, ProviderId, Route, RouteId};
use hull_runtime::{
    DeliverSeatMessageInput, HostProviderRouteSettings, ProviderRegistration, Runtime,
    SeatMessageExecution, ShutdownMode, ToolRegistration, testing::ScriptedProvider,
};
use hull_store::Store;
use tokio::sync::Notify;

async fn open_runtime(root: &std::path::Path, provider: Arc<ScriptedProvider>) -> Runtime {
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
    let runtime = Runtime::open_with_tools(
        root,
        routes,
        vec![ProviderRegistration {
            id: provider_id,
            name: "scripted".into(),
            adapter: provider,
        }],
        vec![ToolRegistration::skill(root)],
        None,
    )
    .await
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

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "The gated turn, restart and next admission form one persistence scenario."
)]
async fn host_lead_keeps_its_model_and_applies_pending_after_restart() {
    let root = tempfile::tempdir().unwrap();
    let started = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let provider = Arc::new(
        ScriptedProvider::new(vec![vec![Ok(ProviderEvent::Completed)]])
            .with_gate(started.clone(), release.clone()),
    );
    let runtime = open_runtime(root.path(), provider).await;
    let seat = runtime.hull_seat_id();
    let selection = runtime
        .seat_model_selection(None, seat)
        .await
        .unwrap()
        .selection;
    let selection = runtime
        .request_seat_model_change(
            None,
            seat,
            selection.revision,
            SeatModelRoute::new("route-a").unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(
        selection.current,
        Some(SeatModelRoute::new("route-a").unwrap())
    );
    runtime
        .set_initial_host_provider_route_settings(HostProviderRouteSettings {
            default_route: Some(RouteId::from("route-b")),
            configured_routes: vec![RouteId::from("route-a"), RouteId::from("route-b")],
            ..HostProviderRouteSettings::default()
        })
        .unwrap();
    let first = RunId::new();
    let worker = runtime.clone();
    let active = tokio::spawn(async move {
        worker
            .send_to_seat_with_cancellation(
                host_model_message(seat, first),
                tokio_util::sync::CancellationToken::new(),
            )
            .await
    });
    tokio::time::timeout(std::time::Duration::from_secs(5), started.notified())
        .await
        .unwrap();
    assert_eq!(
        runtime
            .run_record(None, first)
            .await
            .unwrap()
            .unwrap()
            .route_id,
        "route-a"
    );
    let target = SeatModelRoute::new("route-b").unwrap();
    let pending = runtime
        .request_seat_model_change(None, seat, selection.revision, target.clone())
        .await
        .unwrap();
    assert_eq!(pending.pending, Some(target.clone()));
    release.notify_one();
    active.await.unwrap().unwrap();
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    drop(runtime);
    let resumed_provider = Arc::new(ScriptedProvider::new(vec![vec![Ok(
        ProviderEvent::Completed,
    )]]));
    let reopened = open_runtime(root.path(), resumed_provider.clone()).await;
    let saved = reopened
        .seat_model_selection(None, seat)
        .await
        .unwrap()
        .selection;
    assert_eq!(saved.pending, Some(target.clone()));
    let duplicate = reopened
        .send_to_seat_with_cancellation(
            host_model_message(seat, first),
            tokio_util::sync::CancellationToken::new(),
        )
        .await
        .unwrap();
    let duplicate_started = duplicate.admitted.await;
    assert!(
        matches!(
            duplicate_started,
            Ok(Err(hull_runtime::RuntimeError::Store(failure))) if failure.direct_kind() == hull_runtime::RuntimeStoreErrorKind::InvalidTransition
        ),
        "an existing run ID must reject admission at the Store run insert"
    );
    assert_eq!(
        reopened
            .seat_model_selection(None, seat)
            .await
            .unwrap()
            .selection,
        saved,
        "failed admission must roll back the pending selection"
    );
    assert_eq!(
        resumed_provider.request_count(),
        0,
        "a rejected admission must not call the provider"
    );
    let next = RunId::new();
    let next_delivery = reopened
        .send_to_seat_with_cancellation(
            host_model_message(seat, next),
            tokio_util::sync::CancellationToken::new(),
        )
        .await
        .unwrap();
    let next_started = next_delivery.admitted.await;
    next_started.unwrap().unwrap();
    assert_eq!(
        reopened
            .run_record(None, next)
            .await
            .unwrap()
            .unwrap()
            .route_id,
        "route-b"
    );
    assert_eq!(
        reopened
            .seat_model_selection(None, seat)
            .await
            .unwrap()
            .selection
            .current,
        Some(target)
    );
    reopened.shutdown(ShutdownMode::Drain).await.unwrap();
}

fn host_model_message(seat: SeatId, run: RunId) -> DeliverSeatMessageInput {
    DeliverSeatMessageInput {
        seat,
        message: Message::new(
            MessageId::new(),
            Role::User,
            vec![ContentBlock::Text {
                text: "Hello".into(),
            }],
        ),
        execution: SeatMessageExecution {
            run,
            work: None,
            route: RouteId::from("route-b"),
            max_output_tokens: Some(32),
        },
    }
}

#[tokio::test]
async fn unselected_seat_pins_the_default_at_first_admission() {
    let root = tempfile::tempdir().unwrap();
    let provider = Arc::new(ScriptedProvider::new(vec![vec![Ok(
        ProviderEvent::Completed,
    )]]));
    let runtime = open_runtime(root.path(), provider).await;
    let (project, seat) = catalog_seat(&runtime, root.path()).await;
    assert!(
        runtime
            .seat_model_selection(project, seat)
            .await
            .unwrap()
            .selection
            .current
            .is_none()
    );

    let mut settings = runtime
        .active_host_provider_route_settings()
        .unwrap()
        .unwrap();
    settings.default_route = Some(RouteId::from("route-b"));
    runtime
        .set_initial_host_provider_route_settings(settings.clone())
        .unwrap();
    let task = TaskId::new();
    runtime
        .create_task(project, task, "Work".into(), seat)
        .await
        .unwrap();
    generate_catalog_turn(&runtime, (project, seat, task), RunId::new(), "hello")
        .await
        .unwrap();
    let selected = Some(SeatModelRoute::new("route-b").unwrap());
    assert_eq!(
        runtime
            .seat_model_selection(project, seat)
            .await
            .unwrap()
            .selection
            .current,
        selected
    );

    settings.default_route = Some(RouteId::from("route-a"));
    runtime
        .set_initial_host_provider_route_settings(settings)
        .unwrap();
    assert_eq!(
        runtime
            .seat_model_selection(project, seat)
            .await
            .unwrap()
            .selection
            .current,
        selected
    );
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    drop(runtime);
    let reopened = open_runtime(root.path(), Arc::new(ScriptedProvider::new(vec![]))).await;
    assert_eq!(
        reopened
            .seat_model_selection(project, seat)
            .await
            .unwrap()
            .selection
            .current,
        selected
    );
    reopened.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn new_seat_stays_unselected_when_the_host_default_changes() {
    let root = tempfile::tempdir().unwrap();
    let runtime = open_runtime(root.path(), Arc::new(ScriptedProvider::new(vec![]))).await;
    let (project, seat) = catalog_seat(&runtime, root.path()).await;
    std::fs::write(root.path().join("provider-routes.json"), r#"{"default_route":"route-b","routes":[{"id":"route-a","provider_id":"ollama-a","provider":"chat_completions","preset":"ollama","model":"route-a"},{"id":"route-b","provider_id":"ollama-b","provider":"chat_completions","preset":"ollama","model":"route-b"}]}"#).unwrap();
    runtime.refresh_host_provider_routes(root.path()).unwrap();
    let selection = runtime.seat_model_selection(project, seat).await.unwrap();
    assert_eq!(selection.selection.current, None);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn existing_unselected_seat_stays_unselected_until_admission() {
    let root = tempfile::tempdir().unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    let store = Store::open(root.path().join("hull.sqlite")).unwrap();
    store
        .create_project(project, "Existing", root.path())
        .unwrap();
    store
        .create_seat(project, seat, "Builder", "worker")
        .unwrap();
    drop(store);
    let runtime = open_runtime(root.path(), Arc::new(ScriptedProvider::new(vec![]))).await;
    assert_eq!(
        runtime
            .seat_model_selection(project, seat)
            .await
            .unwrap()
            .selection
            .current,
        None
    );
    std::fs::write(root.path().join("provider-routes.json"), r#"{"default_route":"route-b","routes":[{"id":"route-a","provider_id":"ollama-a","provider":"chat_completions","preset":"ollama","model":"route-a"},{"id":"route-b","provider_id":"ollama-b","provider":"chat_completions","preset":"ollama","model":"route-b"}]}"#).unwrap();
    runtime.refresh_host_provider_routes(root.path()).unwrap();
    assert_eq!(
        runtime
            .seat_model_selection(project, seat)
            .await
            .unwrap()
            .selection
            .current,
        None
    );
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

async fn catalog_seat(runtime: &Runtime, root: &std::path::Path) -> (ProjectId, SeatId) {
    let project = ProjectId::new();
    let seat = SeatId::new();
    runtime
        .create_project(project, "Catalog".into(), root.to_path_buf())
        .await
        .unwrap();
    runtime
        .create_seat(project, seat, "Builder".into(), "worker".into())
        .await
        .unwrap();
    (project, seat)
}

async fn open_scripted_catalog_runtime(
    root: &std::path::Path,
    settings: HostProviderRouteSettings,
) -> Runtime {
    let provider = Arc::new(ScriptedProvider::new(vec![vec![Ok(
        ProviderEvent::Completed,
    )]]));
    let routes = settings
        .route_summaries
        .iter()
        .map(|summary| {
            Route::new(
                summary.id.clone(),
                ProviderId::from(summary.provider_id.as_str()),
                "https://example.invalid",
                summary.model.clone(),
                None,
            )
        })
        .collect();
    let providers = settings
        .route_summaries
        .iter()
        .map(|summary| ProviderRegistration {
            id: ProviderId::from(summary.provider_id.as_str()),
            name: summary.provider_id.clone(),
            adapter: provider.clone(),
        })
        .collect();
    let runtime = Runtime::open_with_tools(
        root,
        routes,
        providers,
        vec![ToolRegistration::skill(root)],
        None,
    )
    .await
    .unwrap();
    runtime
        .set_initial_host_provider_route_settings(settings)
        .unwrap();
    runtime
}

fn catalog_request(project: ProjectId, seat: SeatId) -> hull_runtime::CatalogModelRequest {
    hull_runtime::CatalogModelRequest {
        project: Some(project),
        seat,
        expected_revision: 0,
        source_route: RouteId::from("base"),
        model: "scripted-model".into(),
    }
}

async fn sentinel_runtime(root: &std::path::Path, provider: Arc<ScriptedProvider>) -> Runtime {
    let provider_id = ProviderId::from("scripted");
    Runtime::open_with_providers(
        root,
        vec![Route::new(
            RouteId::from("seat-model-selection"),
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
    )
    .await
    .unwrap()
}

#[tokio::test]
async fn sentinel_named_route_does_not_become_a_missing_host_default() {
    let root = tempfile::tempdir().unwrap();
    let provider = Arc::new(ScriptedProvider::new(vec![vec![Ok(
        ProviderEvent::Completed,
    )]]));
    let runtime = sentinel_runtime(root.path(), provider.clone()).await;
    let (project, seat) = catalog_seat(&runtime, root.path()).await;
    let task = TaskId::new();
    runtime
        .create_task(project, task, "Work".into(), seat)
        .await
        .unwrap();
    let view = runtime.seat_model_selection(project, seat).await.unwrap();
    assert!(matches!(
        view.current_route,
        hull_runtime::SeatModelRouteStatus::Unavailable {
            reason: hull_runtime::SeatModelUnavailableReason::HostRouteSettingsUnavailable
        }
    ));
    let before = view.selection;
    assert_eq!(before.current, None);
    let result =
        generate_catalog_turn(&runtime, (project, seat, task), RunId::new(), "hello").await;
    let count = provider.request_count();
    let after = runtime
        .seat_model_selection(project, seat)
        .await
        .unwrap()
        .selection;
    assert!(
        matches!(
            result,
            Err(hull_runtime::RuntimeError::SeatModelRouteUnavailable)
        ),
        "sentinel must not supply a missing default: result={result:?}, requests={count}, current={:?}",
        after.current
    );
    assert_eq!(count, 0);
    assert_eq!(after, before);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn saved_explicit_sentinel_route_survives_restart_without_host_settings() {
    let root = tempfile::tempdir().unwrap();
    let provider = Arc::new(ScriptedProvider::new(vec![vec![Ok(
        ProviderEvent::Completed,
    )]]));
    let runtime = sentinel_runtime(root.path(), provider).await;
    runtime
        .set_initial_host_provider_route_settings(HostProviderRouteSettings {
            default_route: Some(RouteId::from("seat-model-selection")),
            configured_routes: vec![RouteId::from("seat-model-selection")],
            ..HostProviderRouteSettings::default()
        })
        .unwrap();
    let (project, seat) = catalog_seat(&runtime, root.path()).await;
    let task = TaskId::new();
    runtime
        .create_task(project, task, "Work".into(), seat)
        .await
        .unwrap();
    let revision = runtime
        .seat_model_selection(project, seat)
        .await
        .unwrap()
        .selection
        .revision;
    let saved = runtime
        .request_seat_model_change(
            project,
            seat,
            revision,
            SeatModelRoute::new("seat-model-selection").unwrap(),
        )
        .await
        .unwrap();
    assert_sentinel_selection(&runtime, project, seat).await;
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    drop(runtime);

    let provider = Arc::new(ScriptedProvider::new(vec![vec![Ok(
        ProviderEvent::Completed,
    )]]));
    let reopened = sentinel_runtime(root.path(), provider.clone()).await;
    reopened.pin_project_roots().await.unwrap();
    let view = reopened.seat_model_selection(project, seat).await.unwrap();
    assert_eq!(view.selection, saved);
    assert!(
        matches!(view.current_route, hull_runtime::SeatModelRouteStatus::Configured { ref route_id, .. } if route_id.as_str() == "seat-model-selection")
    );
    generate_catalog_turn(&reopened, (project, seat, task), RunId::new(), "hello")
        .await
        .unwrap();
    assert_eq!(provider.request_count(), 1);
    assert_eq!(
        reopened
            .seat_model_selection(project, seat)
            .await
            .unwrap()
            .selection,
        saved
    );
    reopened.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn unavailable_provider_settings_block_saved_explicit_sentinel_route() {
    let root = tempfile::tempdir().unwrap();
    let provider = Arc::new(ScriptedProvider::new(vec![vec![Ok(
        ProviderEvent::Completed,
    )]]));
    let runtime = sentinel_runtime(root.path(), provider.clone()).await;
    runtime
        .set_initial_host_provider_route_settings(HostProviderRouteSettings {
            default_route: Some(RouteId::from("seat-model-selection")),
            configured_routes: vec![RouteId::from("seat-model-selection")],
            ..HostProviderRouteSettings::default()
        })
        .unwrap();
    let (project, seat) = catalog_seat(&runtime, root.path()).await;
    let task = TaskId::new();
    runtime
        .create_task(project, task, "Work".into(), seat)
        .await
        .unwrap();
    let revision = runtime
        .seat_model_selection(project, seat)
        .await
        .unwrap()
        .selection
        .revision;
    runtime
        .request_seat_model_change(
            project,
            seat,
            revision,
            SeatModelRoute::new("seat-model-selection").unwrap(),
        )
        .await
        .unwrap();
    assert_sentinel_selection(&runtime, project, seat).await;
    runtime
        .set_initial_host_provider_route_settings(HostProviderRouteSettings {
            provider_config_unavailable: true,
            ..HostProviderRouteSettings::default()
        })
        .unwrap();
    let view = runtime.seat_model_selection(project, seat).await.unwrap();
    assert!(matches!(
        view.current_route,
        hull_runtime::SeatModelRouteStatus::Unavailable {
            reason: hull_runtime::SeatModelUnavailableReason::ProviderConfigurationUnavailable
        }
    ));
    assert!(matches!(
        generate_catalog_turn(&runtime, (project, seat, task), RunId::new(), "hello").await,
        Err(hull_runtime::RuntimeError::ProviderConfigurationUnavailable)
    ));
    assert_eq!(provider.request_count(), 0);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

fn sentinel_message(
    project: ProjectId,
    seat: SeatId,
    task: TaskId,
    run: RunId,
) -> DeliverSeatMessageInput {
    DeliverSeatMessageInput {
        seat,
        message: Message::new(
            MessageId::new(),
            Role::User,
            vec![ContentBlock::Text {
                text: "hello".into(),
            }],
        ),
        execution: SeatMessageExecution {
            run,
            work: Some((Scope::of_project(project), task)),
            route: RouteId::from("seat-model-selection"),
            max_output_tokens: None,
        },
    }
}

async fn assert_sentinel_selection(runtime: &Runtime, project: ProjectId, seat: SeatId) {
    assert_eq!(
        runtime
            .seat_model_selection(project, seat)
            .await
            .unwrap()
            .selection
            .current,
        Some(SeatModelRoute::new("seat-model-selection").unwrap())
    );
}

async fn wait_for_sentinel_gate(started: &Notify) {
    tokio::time::timeout(std::time::Duration::from_secs(5), started.notified())
        .await
        .unwrap();
}

#[tokio::test]
async fn explicit_sentinel_route_survives_queued_seat_delivery() {
    let root = tempfile::tempdir().unwrap();
    let started = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let provider = Arc::new(
        ScriptedProvider::new(vec![vec![Ok(ProviderEvent::Completed)]])
            .with_gate(started.clone(), release.clone()),
    );
    let runtime = sentinel_runtime(root.path(), provider.clone()).await;
    let (project, seat) = catalog_seat(&runtime, root.path()).await;
    let task = TaskId::new();
    runtime
        .create_task(project, task, "Queue".into(), seat)
        .await
        .unwrap();
    let first_run = RunId::new();
    let sender = runtime.clone();
    let first = tokio::spawn(async move {
        sender
            .send_to_seat_with_cancellation(
                sentinel_message(project, seat, task, first_run),
                tokio_util::sync::CancellationToken::new(),
            )
            .await
    });
    wait_for_sentinel_gate(&started).await;
    let second_run = RunId::new();
    let queued = runtime
        .send_to_seat_with_cancellation(
            sentinel_message(project, seat, task, second_run),
            tokio_util::sync::CancellationToken::new(),
        )
        .await
        .unwrap();
    let admitted = queued.admitted;
    let completion = queued.completion;
    release.notify_one();
    let _first_handle = first.await.unwrap().unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(5), admitted)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    wait_for_sentinel_gate(&started).await;
    release.notify_one();
    tokio::time::timeout(std::time::Duration::from_secs(5), completion)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(provider.request_count(), 2);
    assert_sentinel_selection(&runtime, project, seat).await;
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn pending_project_message_does_not_treat_placeholder_as_a_default() {
    let root = tempfile::tempdir().unwrap();
    let database = root.path().join("hull.sqlite");
    let provider = Arc::new(ScriptedProvider::new(vec![vec![Ok(
        ProviderEvent::Completed,
    )]]));
    let runtime = sentinel_runtime(root.path(), provider.clone()).await;
    let (project, seat) = catalog_seat(&runtime, root.path()).await;
    let task = TaskId::new();
    runtime
        .create_task(project, task, "Pending".into(), seat)
        .await
        .unwrap();
    let pending = hull_store::PendingMessage {
        id: MessageId::new(),
        seat,
        work: Some((project, task)),
        from_seat: runtime.hull_seat_id(),
        text: "Please continue".into(),
        display_text: None,
        created_at: hull_core::Timestamp::now(),
    };
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    drop(runtime);
    Store::open(&database)
        .unwrap()
        .insert_pending_message(&pending, None, None)
        .unwrap();
    let runtime = sentinel_runtime(root.path(), provider.clone()).await;
    runtime.pin_project_roots().await.unwrap();
    let mut changes = runtime.subscribe_changes();
    runtime
        .open_projects_with_pending_messages(root.path())
        .await
        .unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            if let hull_runtime::RuntimeChange::Run(change) = changes.recv().await.unwrap()
                && change.project == Some(project)
                && change.owner == seat
            {
                assert!(change.state.is_none());
                break;
            }
        }
    })
    .await
    .expect("the pending delivery attempt must finish");
    assert_eq!(provider.request_count(), 0);

    assert_eq!(
        runtime
            .seat_model_selection(project, seat)
            .await
            .unwrap()
            .selection
            .current,
        None
    );
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    assert_eq!(
        Store::open(&database)
            .unwrap()
            .pending_messages(Some(project))
            .unwrap(),
        vec![pending]
    );
}

#[tokio::test]
async fn signed_out_base_cannot_create_catalog_route() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("provider-routes.json");
    let original = br#"{"default_route":"base","routes":[{"id":"base","provider_id":"openai-main","provider":"openai","endpoint":"https://api.openai.com/v1","model":"gpt-6-luna","auth":"openai_siwc"}]}"#;
    std::fs::write(&path, original).unwrap();
    let runtime = open_runtime(root.path(), Arc::new(ScriptedProvider::new(vec![]))).await;
    runtime.refresh_host_provider_routes(root.path()).unwrap();
    let (project, seat) = catalog_seat(&runtime, root.path()).await;
    let request = catalog_request(project, seat);
    assert!(
        runtime
            .request_catalog_model_change(root.path(), request)
            .await
            .is_err()
    );
    assert_eq!(std::fs::read(path).unwrap(), original);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

async fn generate_catalog_turn(
    runtime: &Runtime,
    scope: (ProjectId, SeatId, TaskId),
    run: RunId,
    text: &str,
) -> Result<(), hull_runtime::RuntimeError> {
    let (project, seat, task) = scope;
    runtime
        .generate_with_seat_model_selection(
            run,
            task,
            Scope::of_project(project),
            seat,
            vec![Message::new(
                MessageId::new(),
                Role::User,
                vec![ContentBlock::Text { text: text.into() }],
            )],
            Some(32),
            None,
        )
        .await
}

#[tokio::test]
async fn active_turn_keeps_catalog_change_pending() {
    let root = tempfile::tempdir().unwrap();
    std::fs::write(root.path().join("provider-routes.json"), r#"{"default_route":"base","routes":[{"id":"base","provider_id":"openai-main","provider":"openai","endpoint":"https://api.openai.com/v1","model":"gpt-6-luna"}]}"#).unwrap();
    let started = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let provider = Arc::new(
        ScriptedProvider::new(vec![vec![Ok(ProviderEvent::Completed)]])
            .with_gate(started.clone(), release.clone()),
    );
    let runtime = open_runtime(root.path(), provider).await;
    let (project, seat) = catalog_seat(&runtime, root.path()).await;
    let task = TaskId::new();
    runtime
        .create_task(project, task, "Work".into(), seat)
        .await
        .unwrap();
    let worker = runtime.clone();
    let run = tokio::spawn(async move {
        generate_catalog_turn(&worker, (project, seat, task), RunId::new(), "hello").await
    });
    tokio::time::timeout(std::time::Duration::from_secs(5), started.notified())
        .await
        .unwrap();
    runtime.refresh_host_provider_routes(root.path()).unwrap();
    let mut request = catalog_request(project, seat);
    request.expected_revision = runtime
        .seat_model_selection(project, seat)
        .await
        .unwrap()
        .selection
        .revision;
    let saved = runtime
        .request_catalog_model_change(root.path(), request)
        .await
        .unwrap();
    assert_eq!(saved.current, Some(SeatModelRoute::new("route-a").unwrap()));
    assert!(saved.pending.is_some());
    release.notify_one();
    run.await.unwrap().unwrap();
    let after = runtime.seat_model_selection(project, seat).await.unwrap();
    assert_eq!(after.selection.pending, saved.pending);
    let settings = runtime
        .active_host_provider_route_settings()
        .unwrap()
        .unwrap();
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    drop(runtime);
    assert_catalog_applied_on_next_turn(
        root.path(),
        settings,
        (project, seat, task),
        saved.pending.unwrap(),
    )
    .await;
}

async fn assert_catalog_applied_on_next_turn(
    root: &std::path::Path,
    settings: HostProviderRouteSettings,
    scope: (ProjectId, SeatId, TaskId),
    target: SeatModelRoute,
) {
    let (project, seat, task) = scope;
    let runtime = open_scripted_catalog_runtime(root, settings).await;
    assert_eq!(
        runtime
            .seat_model_selection(project, seat)
            .await
            .unwrap()
            .selection
            .pending,
        Some(target.clone())
    );
    let run = RunId::new();
    generate_catalog_turn(&runtime, (project, seat, task), run, "next")
        .await
        .unwrap();
    let selection = runtime
        .seat_model_selection(project, seat)
        .await
        .unwrap()
        .selection;
    assert_eq!(selection.current, Some(target.clone()));
    assert_eq!(selection.pending, None);
    let route = target;
    assert_eq!(
        runtime
            .run_record(Some(project), run)
            .await
            .unwrap()
            .unwrap()
            .route_id,
        route.route_id
    );
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn runtime_discovers_models_from_a_configured_provider_route() {
    let root = tempfile::tempdir().unwrap();
    let route_id = RouteId::from("connected-openai");
    let settings = HostProviderRouteSettings {
        route_summaries: vec![hull_runtime::ConfiguredRouteSummary {
            enabled: true,
            id: route_id.clone(),
            provider_id: "scripted".to_owned(),
            credential_route: None,
            model: "configured-model".to_owned(),
            provider_name: "OpenAI",
            oauth_provider: None,
            supports_effort: true,
            allows_keyless: false,
            has_credential_metadata: true,
        }],
        configured_routes: vec![route_id.clone()],
        ..HostProviderRouteSettings::default()
    };
    let runtime = open_scripted_catalog_runtime(root.path(), settings).await;

    let discovered = runtime
        .discover_route_models_identified(route_id, tokio_util::sync::CancellationToken::new())
        .await
        .unwrap();

    assert!(!discovered.built_in);
    assert_eq!(
        discovered.outcome,
        hull_runtime::RouteModelDiscovery::Complete {
            models: vec![hull_providers::ProviderModel {
                supported_efforts: Vec::new(),
                id: "scripted-model".to_owned(),
                display_name: None,
                context_window_tokens: None,
                max_output_tokens: None,
                pricing: None,
            }]
        }
    );
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn cached_live_models_survive_restart_and_failed_refresh_but_not_route_change() {
    use std::sync::atomic::{AtomicBool, Ordering};
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

    let root = tempfile::tempdir().unwrap();
    let home = root.path().join("home");
    std::fs::create_dir(&home).unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}/v1", listener.local_addr().unwrap());
    let fail = Arc::new(AtomicBool::new(false));
    let server_fail = fail.clone();
    let server = tokio::spawn(async move {
        loop {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut buffer = [0; 4096];
            assert!(socket.read(&mut buffer).await.unwrap() > 0);
            let response = if server_fail.load(Ordering::Acquire) {
                "HTTP/1.1 500 Internal Server Error\r\ncontent-length: 0\r\nconnection: close\r\n\r\n".to_owned()
            } else {
                let body = r#"{"data":[{"id":"live-older","name":"Older model","context_length":32768,"max_tokens":4096,"pricing":{"prompt":"0.000001"}},{"id":"live-new"}],"has_more":false}"#;
                format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                )
            };
            socket.write_all(response.as_bytes()).await.unwrap();
        }
    });
    let path = hull_runtime::host_provider_routes_path(root.path());
    let config = |endpoint: &str| {
        serde_json::json!({"default_route":"a","routes":[
            {"id":"a","provider_id":"a","provider":"chat_completions","endpoint":endpoint,"model":"selected-old"}
        ]})
    };
    std::fs::write(&path, serde_json::to_vec(&config(&endpoint)).unwrap()).unwrap();
    let environment = hull_runtime::capture_login_shell_environment(
        std::path::Path::new("/bin/sh"),
        vec![("HOME".into(), home.into_os_string())],
        tokio_util::sync::CancellationToken::new(),
    )
    .await
    .unwrap();
    let runtime = hull_runtime::open_project_free_host_runtime(root.path(), environment.clone())
        .await
        .unwrap()
        .runtime;
    let route = RouteId::from("a");
    assert!(
        runtime
            .cached_route_models(root.path(), route.clone())
            .await
            .unwrap()
            .is_none()
    );
    let live = runtime
        .discover_route_models_identified(route.clone(), tokio_util::sync::CancellationToken::new())
        .await
        .unwrap();
    assert!(
        matches!(&live.outcome, hull_runtime::RouteModelDiscovery::Complete { models } if models.iter().map(|model| model.id.as_str()).collect::<Vec<_>>() == ["live-older", "live-new"])
    );
    assert!(
        matches!(&live.outcome, hull_runtime::RouteModelDiscovery::Complete { models }
        if models[0].display_name.as_deref() == Some("Older model")
        && models[0].context_window_tokens == Some(32768)
        && models[0].max_output_tokens == Some(4096)
        && models[0].pricing.as_ref().and_then(|price| price.input.as_deref()) == Some("0.000001"))
    );
    runtime
        .cache_route_models(root.path(), route.clone(), &live)
        .await
        .unwrap();
    let mut partial = live.clone();
    partial.outcome = hull_runtime::RouteModelDiscovery::Incomplete { models: vec![] };
    runtime
        .cache_route_models(root.path(), route.clone(), &partial)
        .await
        .unwrap();
    fail.store(true, Ordering::Release);
    let failed_refresh = runtime
        .discover_route_models_identified(route.clone(), tokio_util::sync::CancellationToken::new())
        .await
        .unwrap();
    assert!(!failed_refresh.cached);
    assert!(matches!(
        failed_refresh.outcome,
        hull_runtime::RouteModelDiscovery::Failed { .. }
    ));
    assert_eq!(
        runtime
            .cached_route_models(root.path(), route.clone())
            .await
            .unwrap()
            .unwrap()
            .outcome,
        live.outcome
    );
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    drop(runtime);
    let reopened = hull_runtime::open_project_free_host_runtime(root.path(), environment)
        .await
        .unwrap()
        .runtime;
    let failure = reopened
        .discover_route_models_identified(route.clone(), tokio_util::sync::CancellationToken::new())
        .await
        .unwrap();
    assert!(matches!(
        failure.outcome,
        hull_runtime::RouteModelDiscovery::Failed { .. }
    ));
    reopened
        .cache_route_models(root.path(), route.clone(), &failure)
        .await
        .unwrap();
    let cached = reopened
        .cached_route_models(root.path(), route.clone())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(cached.outcome, live.outcome);
    let cache_file = std::fs::read_dir(root.path().join("model-catalogs"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let mut old_cache: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&cache_file).unwrap()).unwrap();
    old_cache["complete"] = false.into();
    std::fs::write(&cache_file, serde_json::to_vec(&old_cache).unwrap()).unwrap();
    assert!(
        reopened
            .cached_route_models(root.path(), route.clone())
            .await
            .unwrap()
            .is_none()
    );
    std::fs::write(
        &path,
        serde_json::to_vec(&config("http://127.0.0.1:1/v1")).unwrap(),
    )
    .unwrap();
    reopened.refresh_host_provider_routes(root.path()).unwrap();
    assert!(
        reopened
            .cached_route_models(root.path(), route)
            .await
            .unwrap()
            .is_none()
    );
    reopened.shutdown(ShutdownMode::Drain).await.unwrap();
    server.abort();
}

#[tokio::test]
async fn runtime_preserves_incomplete_model_list_status() {
    let root = tempfile::tempdir().unwrap();
    let provider = Arc::new(ScriptedProvider::new(vec![]).with_model_list(
        vec!["first-page-model".to_owned()],
        hull_providers::ModelListCompleteness::Incomplete,
    ));
    let runtime = open_runtime(root.path(), provider).await;

    let discovered = runtime
        .discover_route_models_identified(
            RouteId::from("route-a"),
            tokio_util::sync::CancellationToken::new(),
        )
        .await
        .unwrap()
        .outcome;

    assert_eq!(
        discovered,
        hull_runtime::RouteModelDiscovery::Incomplete {
            models: vec![hull_providers::ProviderModel {
                supported_efforts: Vec::new(),
                id: "first-page-model".to_owned(),
                display_name: None,
                context_window_tokens: None,
                max_output_tokens: None,
                pricing: None,
            }]
        }
    );
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn runtime_maps_model_list_failure_without_partial_ids() {
    let root = tempfile::tempdir().unwrap();
    let provider = Arc::new(
        ScriptedProvider::new(vec![])
            .with_model_list_error(hull_providers::ProviderError::Authentication),
    );
    let runtime = open_runtime(root.path(), provider).await;

    let discovered = runtime
        .discover_route_models_identified(
            RouteId::from("route-a"),
            tokio_util::sync::CancellationToken::new(),
        )
        .await
        .unwrap()
        .outcome;

    assert_eq!(
        discovered,
        hull_runtime::RouteModelDiscovery::Failed {
            reason: "Couldn’t verify this provider sign-in.".to_owned(),
            retryable: false,
        }
    );
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn explicit_catalog_refusal_stays_denied_on_repeat() {
    let root = tempfile::tempdir().unwrap();
    let provider = Arc::new(
        ScriptedProvider::new(vec![]).with_model_list_error(hull_providers::ProviderError::Refused),
    );
    let runtime = open_runtime(root.path(), provider).await;
    for _ in 0..2 {
        let result = runtime
            .discover_route_models_identified(
                RouteId::from("route-a"),
                tokio_util::sync::CancellationToken::new(),
            )
            .await
            .unwrap();
        assert!(result.refused);
        assert!(matches!(
            result.outcome,
            hull_runtime::RouteModelDiscovery::Failed {
                retryable: false,
                ..
            }
        ));
    }
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn model_discovery_distinguishes_local_credentials_from_provider_rejection() {
    use hull_providers::{FailureKind, ProviderError, adapters::AuthError};

    for (error, expected, retryable) in [
        (
            ProviderError::with_source(FailureKind::Authentication, AuthError::unavailable()),
            "Hull couldn’t access the provider credential. Check the connection in Settings, then try again.",
            true,
        ),
        (
            ProviderError::HttpResponse {
                status: 401,
                message: Some("private provider response".to_owned()),
                source: Box::new(ProviderError::Authentication),
            },
            "The provider denied access. Check the credentials and permissions, then try again.",
            false,
        ),
        (
            ProviderError::HttpResponse {
                status: 403,
                message: Some("private provider response".to_owned()),
                source: Box::new(ProviderError::Authentication),
            },
            "The provider denied access. Check the credentials and permissions, then try again.",
            false,
        ),
    ] {
        let root = tempfile::tempdir().unwrap();
        let provider = Arc::new(ScriptedProvider::new(vec![]).with_model_list_error(error));
        let runtime = open_runtime(root.path(), provider).await;
        let discovered = runtime
            .discover_route_models_identified(
                RouteId::from("route-a"),
                tokio_util::sync::CancellationToken::new(),
            )
            .await
            .unwrap()
            .outcome;
        assert_eq!(
            discovered,
            hull_runtime::RouteModelDiscovery::Failed {
                reason: expected.to_owned(),
                retryable,
            }
        );
        runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    }
}

#[tokio::test]
async fn host_catalog_refusal_is_shared_until_catalog_configuration_changes() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    let root = tempfile::tempdir().unwrap();
    let home = root.path().join("home");
    std::fs::create_dir(&home).unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}/v1", listener.local_addr().unwrap());
    let count = Arc::new(AtomicUsize::new(0));
    let server_count = count.clone();
    let server = tokio::spawn(async move {
        loop {
            let (mut socket, _) = listener.accept().await.unwrap();
            server_count.fetch_add(1, Ordering::AcqRel);
            let mut buffer = [0; 4096];
            assert!(socket.read(&mut buffer).await.unwrap() > 0);
            socket
                .write_all(
                    b"HTTP/1.1 403 Forbidden\r\ncontent-length: 0\r\nconnection: close\r\n\r\n",
                )
                .await
                .unwrap();
        }
    });
    let config = |endpoint: &str| {
        serde_json::json!({"default_route":"a","routes":[
            {"id":"a","provider_id":"a","provider":"chat_completions","endpoint":endpoint,"model":"one"},
            {"id":"b","provider_id":"b","provider":"chat_completions","endpoint":format!("{endpoint}/"),"model":"two"},
            {"id":"c","provider_id":"c","provider":"chat_completions","endpoint":endpoint,"credential_route":"a","model":"three"}
        ]})
    };
    let path = hull_runtime::host_provider_routes_path(root.path());
    std::fs::write(&path, serde_json::to_vec(&config(&endpoint)).unwrap()).unwrap();
    let environment = hull_runtime::capture_login_shell_environment(
        std::path::Path::new("/bin/sh"),
        vec![("HOME".into(), home.into_os_string())],
        tokio_util::sync::CancellationToken::new(),
    )
    .await
    .unwrap();
    let runtime = hull_runtime::open_project_free_host_runtime(root.path(), environment)
        .await
        .unwrap()
        .runtime;
    let (a, b, c) = tokio::join!(
        runtime.discover_route_models_identified(
            RouteId::from("a"),
            tokio_util::sync::CancellationToken::new()
        ),
        runtime.discover_route_models_identified(
            RouteId::from("b"),
            tokio_util::sync::CancellationToken::new()
        ),
        runtime.discover_route_models_identified(
            RouteId::from("c"),
            tokio_util::sync::CancellationToken::new()
        ),
    );
    let a = a.unwrap();
    assert!(a.refused);
    assert!(matches!(
        a.outcome,
        hull_runtime::RouteModelDiscovery::Failed {
            retryable: false,
            ..
        }
    ));
    let original_identity = a.identity.unwrap();
    assert_eq!(
        runtime
            .catalog_request_identity(&RouteId::from("a"))
            .unwrap(),
        Some(original_identity.clone())
    );
    assert_eq!(
        runtime
            .catalog_request_identity(&RouteId::from("b"))
            .unwrap(),
        Some(original_identity.clone())
    );
    assert!(matches!(
        b.unwrap().outcome,
        hull_runtime::RouteModelDiscovery::Failed {
            retryable: false,
            ..
        }
    ));
    assert!(matches!(
        c.unwrap().outcome,
        hull_runtime::RouteModelDiscovery::Failed {
            retryable: false,
            ..
        }
    ));
    assert_eq!(count.load(Ordering::Acquire), 1);
    runtime.refresh_host_provider_routes(root.path()).unwrap();
    assert_eq!(
        runtime
            .catalog_request_identity(&RouteId::from("a"))
            .unwrap(),
        Some(original_identity.clone())
    );
    let again = runtime
        .discover_route_models_identified(
            RouteId::from("a"),
            tokio_util::sync::CancellationToken::new(),
        )
        .await
        .unwrap()
        .outcome;
    assert!(matches!(
        again,
        hull_runtime::RouteModelDiscovery::Failed {
            retryable: false,
            ..
        }
    ));
    assert_eq!(count.load(Ordering::Acquire), 1);
    std::fs::write(
        &path,
        serde_json::to_vec(&config(&format!("{endpoint}/new"))).unwrap(),
    )
    .unwrap();
    runtime.refresh_host_provider_routes(root.path()).unwrap();
    assert_ne!(
        runtime
            .catalog_request_identity(&RouteId::from("a"))
            .unwrap(),
        Some(original_identity)
    );
    let changed = runtime
        .discover_route_models_identified(
            RouteId::from("a"),
            tokio_util::sync::CancellationToken::new(),
        )
        .await
        .unwrap()
        .outcome;
    assert!(matches!(
        changed,
        hull_runtime::RouteModelDiscovery::Failed {
            retryable: false,
            ..
        }
    ));
    assert_eq!(count.load(Ordering::Acquire), 2);
    let loaded = hull_runtime::load_host_provider_routes(root.path()).unwrap();
    let mut routes = loaded.routes;
    for route in &mut routes {
        route.provider = ProviderId::from("a");
    }
    let injected =
        Runtime::open_with_providers(&root.path().join("injected"), routes, loaded.providers)
            .await
            .unwrap();
    let (a, b) = tokio::join!(
        injected.discover_route_models_identified(
            RouteId::from("a"),
            tokio_util::sync::CancellationToken::new()
        ),
        injected.discover_route_models_identified(
            RouteId::from("a"),
            tokio_util::sync::CancellationToken::new()
        ),
    );
    assert!(matches!(
        a.unwrap().outcome,
        hull_runtime::RouteModelDiscovery::Failed {
            retryable: false,
            ..
        }
    ));
    assert!(matches!(
        b.unwrap().outcome,
        hull_runtime::RouteModelDiscovery::Failed {
            retryable: false,
            ..
        }
    ));
    assert_eq!(count.load(Ordering::Acquire), 3);
    injected.shutdown(ShutdownMode::Drain).await.unwrap();
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    server.abort();
    assert!(server.await.unwrap_err().is_cancelled());
}

#[tokio::test]
async fn transient_authentication_failure_does_not_permanently_block_catalog() {
    struct RefreshFailure(std::sync::atomic::AtomicUsize);
    impl hull_providers::Provider for RefreshFailure {
        fn list_models(
            &self,
            _: &Route,
            _: tokio_util::sync::CancellationToken,
        ) -> hull_providers::ProviderFuture<
            '_,
            Result<hull_providers::ProviderModelList, hull_providers::ProviderError>,
        > {
            Box::pin(async move {
                if self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0 {
                    Err(hull_providers::ProviderError::with_source(
                        hull_providers::FailureKind::Authentication,
                        std::io::Error::other("synthetic token refresh transport failure"),
                    ))
                } else {
                    Ok(hull_providers::ProviderModelList {
                        models: vec![hull_providers::ProviderModel {
                            supported_efforts: Vec::new(),
                            id: "recovered".into(),
                            display_name: None,
                            context_window_tokens: None,
                            max_output_tokens: None,
                            pricing: None,
                        }],
                        completeness: hull_providers::ModelListCompleteness::Complete,
                        source_host: None,
                        http_status: None,
                    })
                }
            })
        }
        fn stream(
            &self,
            _: hull_providers::ProviderRequest,
            _: tokio_util::sync::CancellationToken,
        ) -> hull_providers::ProviderFuture<
            '_,
            Result<hull_providers::ProviderStream, hull_providers::ProviderError>,
        > {
            Box::pin(async { Err(hull_providers::ProviderError::UnsupportedCapability) })
        }
    }
    let root = tempfile::tempdir().unwrap();
    let provider = Arc::new(RefreshFailure(std::sync::atomic::AtomicUsize::new(0)));
    let runtime = Runtime::open_with_providers(
        root.path(),
        vec![Route::new(
            RouteId::from("test"),
            ProviderId::from("test"),
            "https://example.invalid",
            "test",
            None,
        )],
        vec![ProviderRegistration {
            id: ProviderId::from("test"),
            name: "test".into(),
            adapter: provider.clone(),
        }],
    )
    .await
    .unwrap();
    let first = runtime
        .discover_route_models_identified(
            RouteId::from("test"),
            tokio_util::sync::CancellationToken::new(),
        )
        .await
        .unwrap();
    assert!(first.identity.is_some());
    assert!(!first.refused);
    assert!(matches!(
        first.outcome,
        hull_runtime::RouteModelDiscovery::Failed {
            retryable: false,
            ..
        }
    ));
    let second = runtime
        .discover_route_models_identified(
            RouteId::from("test"),
            tokio_util::sync::CancellationToken::new(),
        )
        .await
        .unwrap()
        .outcome;
    assert!(matches!(
        second,
        hull_runtime::RouteModelDiscovery::Complete { .. }
    ));
    assert_eq!(provider.0.load(std::sync::atomic::Ordering::SeqCst), 2);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn unsupported_model_discovery_reports_a_safe_capability_failure() {
    let root = tempfile::tempdir().unwrap();
    let provider = Arc::new(
        ScriptedProvider::new(vec![])
            .with_model_list_error(hull_providers::ProviderError::UnsupportedCapability),
    );
    let runtime = open_runtime(root.path(), provider).await;

    let discovered = runtime
        .discover_route_models_identified(
            RouteId::from("route-a"),
            tokio_util::sync::CancellationToken::new(),
        )
        .await
        .unwrap()
        .outcome;

    assert!(matches!(
        discovered,
        hull_runtime::RouteModelDiscovery::Failed {
            retryable: false,
            ..
        }
    ));
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn model_discovery_reports_catalog_limit_without_returning_partial_ids() {
    let root = tempfile::tempdir().unwrap();
    let provider = Arc::new(
        ScriptedProvider::new(vec![])
            .with_model_list_error(hull_providers::ProviderError::ModelCatalogLimit),
    );
    let runtime = open_runtime(root.path(), provider).await;

    let discovered = runtime
        .discover_route_models_identified(
            RouteId::from("route-a"),
            tokio_util::sync::CancellationToken::new(),
        )
        .await
        .unwrap()
        .outcome;

    assert_eq!(
        discovered,
        hull_runtime::RouteModelDiscovery::Failed {
            reason: hull_providers::ProviderError::ModelCatalogLimit.to_string(),
            retryable: true,
        }
    );
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn runtime_keeps_model_list_cancellation_as_an_error() {
    let root = tempfile::tempdir().unwrap();
    let provider = Arc::new(
        ScriptedProvider::new(vec![])
            .with_model_list_error(hull_providers::ProviderError::Cancelled),
    );
    let runtime = open_runtime(root.path(), provider).await;

    let result = runtime
        .discover_route_models_identified(
            RouteId::from("route-a"),
            tokio_util::sync::CancellationToken::new(),
        )
        .await;

    assert!(matches!(
        result,
        Err(hull_runtime::RuntimeError::Provider(
            hull_providers::ProviderError::Cancelled
        ))
    ));
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn runtime_returns_cancellation_when_discovery_token_is_already_cancelled() {
    let root = tempfile::tempdir().unwrap();
    let runtime = open_runtime(root.path(), Arc::new(ScriptedProvider::new(vec![]))).await;
    let cancellation = tokio_util::sync::CancellationToken::new();
    cancellation.cancel();

    let result = runtime
        .discover_route_models_identified(RouteId::from("route-a"), cancellation)
        .await;

    assert!(matches!(
        result,
        Err(hull_runtime::RuntimeError::Provider(
            hull_providers::ProviderError::Cancelled
        ))
    ));
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn discovered_model_selection_creates_route_and_survives_restart() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("provider-routes.json");
    std::fs::write(&path, r#"{"default_route":"base","routes":[{"id":"base","provider_id":"openai-main","provider":"openai","endpoint":"https://api.openai.com/v1","model":"gpt-6-luna"}]}"#).unwrap();
    let provider = Arc::new(ScriptedProvider::new(vec![]));
    let runtime = open_runtime(root.path(), provider.clone()).await;
    runtime.refresh_host_provider_routes(root.path()).unwrap();
    let (project, seat) = catalog_seat(&runtime, root.path()).await;
    let request = catalog_request(project, seat);
    let mut document: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    document["routes"][0]["endpoint"] = "https://example.com/v1".into();
    std::fs::write(&path, serde_json::to_vec(&document).unwrap()).unwrap();
    let saved = runtime
        .request_catalog_model_change(root.path(), request.clone())
        .await
        .unwrap();
    assert!(saved.pending.is_none());
    let selected = saved.current.clone();
    let settings_after = runtime
        .active_host_provider_route_settings()
        .unwrap()
        .unwrap();
    assert_eq!(settings_after.route_summaries.len(), 2);
    let created = settings_after
        .route_summaries
        .iter()
        .find(|route| route.model == "scripted-model")
        .unwrap();
    assert_eq!(created.credential_route, Some(RouteId::from("base")));
    let document: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    let alias = document["routes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|route| route["id"] == created.id.as_str())
        .unwrap();
    assert_eq!(alias["endpoint"], "https://example.com/v1");
    assert_eq!(provider.request_count(), 0);
    assert_eq!(
        selected,
        Some(SeatModelRoute {
            route_id: created.id.as_str().to_owned()
        })
    );
    assert!(
        runtime
            .request_catalog_model_change(root.path(), request)
            .await
            .is_err(),
        "stale seat revision cannot overwrite the selection"
    );
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    drop(runtime);
    let reopened = open_runtime(root.path(), Arc::new(ScriptedProvider::new(vec![]))).await;
    reopened.refresh_host_provider_routes(root.path()).unwrap();
    let restored = reopened.seat_model_selection(project, seat).await.unwrap();
    assert_eq!(restored.selection.current, selected);
    reopened.shutdown(ShutdownMode::Drain).await.unwrap();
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
    let runtime = open_runtime(root.path(), provider.clone()).await;
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    runtime
        .create_project(project, "Shutdown".into(), root.path().to_path_buf())
        .await
        .unwrap();
    runtime
        .create_seat(project, seat, "Worker".into(), "worker".into())
        .await
        .unwrap();
    runtime
        .create_task(project, task, "Work".into(), seat)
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
    let store = Store::open(root.path().join("hull.sqlite")).unwrap();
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
    let runtime = open_runtime(root.path(), provider.clone()).await;
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    runtime
        .create_project(project, "Queue".into(), root.path().to_path_buf())
        .await
        .unwrap();
    runtime
        .create_seat(project, seat, "Worker".into(), "worker".into())
        .await
        .unwrap();
    runtime
        .create_task(project, task, "Work".into(), seat)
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
        .send_to_seat_with_cancellation(
            DeliverSeatMessageInput {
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
            },
            tokio_util::sync::CancellationToken::new(),
        )
        .await
        .unwrap();
    let queued_started = queued.admitted;
    let mut completion = queued.completion;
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
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        tokio::select! {
            _ = started.notified() => {},
            result = &mut completion => panic!("queued generation exited before provider gate: {result:?}"),
        }
    })
    .await
    .expect("queued generation did not reach provider gate");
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
    let store = Store::open(root.path().join("hull.sqlite")).unwrap();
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
    let runtime = open_runtime(root.path(), provider).await;
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    runtime
        .create_project(project, "Model restart".into(), root.path().to_path_buf())
        .await
        .unwrap();
    runtime
        .create_seat(project, seat, "Worker".into(), "worker".into())
        .await
        .unwrap();
    runtime
        .create_task(project, task, "Work".into(), seat)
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
    let target = SeatModelRoute::new("route-b").unwrap();
    let revision = runtime
        .seat_model_selection(project, seat)
        .await
        .unwrap()
        .selection
        .revision;
    let pending = runtime
        .request_seat_model_change(project, seat, revision, target.clone())
        .await
        .unwrap();
    assert_eq!(
        pending.current,
        Some(SeatModelRoute::new("route-a").unwrap())
    );
    assert_eq!(pending.pending, Some(target.clone()));
    let cleared = runtime
        .request_seat_model_change(
            project,
            seat,
            pending.revision,
            pending.current.clone().unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(cleared.pending, None);
    assert!(matches!(
        runtime
            .request_seat_model_change(project, seat, pending.revision, target.clone())
            .await,
        Err(hull_runtime::RuntimeError::Store(failure)) if failure.direct_kind() == hull_runtime::RuntimeStoreErrorKind::RevisionConflict
    ));
    let replaced = runtime
        .request_seat_model_change(project, seat, cleared.revision, target.clone())
        .await
        .unwrap();
    assert_eq!(replaced.pending, Some(target.clone()));
    let team_file = root.path().join(".hull/team.toml");
    let contents = std::fs::read_to_string(&team_file).unwrap();
    assert!(
        contents
            .lines()
            .any(|line| line.starts_with("model_route = "))
    );
    let without_model = contents
        .lines()
        .filter(|line| !line.starts_with("model_route = "))
        .collect::<Vec<_>>()
        .join("\n");
    std::fs::write(&team_file, without_model).unwrap();
    runtime.project_roster(project, 10).await.unwrap();
    let imported = runtime
        .seat_model_selection(project, seat)
        .await
        .unwrap()
        .selection;
    assert_eq!(
        imported.current,
        Some(SeatModelRoute::new("route-a").unwrap())
    );
    assert_eq!(imported.pending, Some(target.clone()));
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
    )
    .await;
    let saved = restarted.seat_model_selection(project, seat).await.unwrap();
    assert_eq!(
        saved.selection.current,
        Some(SeatModelRoute::new("route-a").unwrap())
    );
    assert_eq!(saved.selection.pending, Some(target.clone()));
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
    assert_eq!(applied.selection.current, Some(target));
    assert_eq!(applied.selection.pending, None);
    restarted.shutdown(ShutdownMode::Drain).await.unwrap();
}
