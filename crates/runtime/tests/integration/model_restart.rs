use std::sync::Arc;

use hull_core::{
    ContentBlock, Message, MessageId, ProjectId, Role, RunId, Scope, SeatId, SeatModelRoute, TaskId,
};
use hull_providers::{ProviderEvent, ProviderId, Route, RouteId};
use hull_runtime::{
    DeliverSeatMessageInput, HostProviderRouteSettings, ProviderRegistration, Runtime,
    SeatMessageExecution, ShutdownMode, ToolRegistration, testing::ScriptedProvider,
};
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
async fn host_lead_keeps_its_model_for_the_running_turn_and_uses_the_new_one_after_restart() {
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
        .request_seat_model_change(None, seat, SeatModelRoute::new("route-a").unwrap())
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
    let changed = runtime
        .request_seat_model_change(None, seat, target.clone())
        .await
        .unwrap();
    assert_eq!(changed.current, Some(target.clone()));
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
    assert_eq!(saved.current, Some(target.clone()));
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
        "a rejected admission must leave the saved selection alone"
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
    let saved = runtime
        .request_seat_model_change(
            project,
            seat,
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
    runtime
        .request_seat_model_change(
            project,
            seat,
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
async fn active_turn_keeps_its_route_when_a_catalog_change_is_saved() {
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
    let saved = runtime
        .request_catalog_model_change(root.path(), catalog_request(project, seat))
        .await
        .unwrap();
    assert_ne!(saved.current, Some(SeatModelRoute::new("route-a").unwrap()));
    release.notify_one();
    run.await.unwrap().unwrap();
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
        saved.current.unwrap(),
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
            .current,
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
            .discover_route_models(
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
