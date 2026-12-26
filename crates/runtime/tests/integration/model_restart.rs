use std::sync::Arc;

use hull_core::{Message, ProjectId, Role, RunId, Scope, SeatId, SeatModelRoute, TaskId};
use hull_providers::{ProviderId, Route, RouteId};
use hull_runtime::{
    DeliverSeatMessageInput, HostProviderRouteSettings, ProviderRegistration, Runtime,
    SeatMessageExecution, ShutdownMode, ToolRegistration,
    testing::{ScriptedProvider, text_turn},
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
            configured_routes: vec![RouteId::from("route-a"), RouteId::from("route-b")],
            route_summaries: ["route-a", "route-b"].map(crate::signed_in).into(),
            ..HostProviderRouteSettings::default()
        })
        .unwrap();
    runtime
}

#[tokio::test]
async fn host_lead_keeps_its_model_for_the_running_turn_and_uses_the_new_one_after_restart() {
    let root = tempfile::tempdir().unwrap();
    let started = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let provider = Arc::new(
        ScriptedProvider::new(vec![text_turn("Done")]).with_gate(started.clone(), release.clone()),
    );
    let runtime = open_runtime(root.path(), provider).await;
    let seat = runtime.hull_seat_id();
    let selection = runtime
        .request_seat_model_change(None, seat, on("route-a"))
        .await
        .unwrap();
    assert_eq!(selection.current, Some(on("route-a")));
    runtime
        .set_initial_host_provider_route_settings(HostProviderRouteSettings {
            configured_routes: vec![RouteId::from("route-a"), RouteId::from("route-b")],
            ..HostProviderRouteSettings::default()
        })
        .unwrap();
    let first = RunId::new();
    let worker = runtime.clone();
    let active =
        tokio::spawn(async move { worker.send_to_seat(host_model_message(seat, first)).await });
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
    let target = on("route-b");
    let changed = runtime
        .request_seat_model_change(None, seat, target.clone())
        .await
        .unwrap();
    assert_eq!(changed.current, Some(target.clone()));
    release.notify_one();
    active.await.unwrap().unwrap();
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    drop(runtime);
    let resumed_provider = Arc::new(ScriptedProvider::new(vec![text_turn("Done")]));
    let reopened = open_runtime(root.path(), resumed_provider.clone()).await;
    let saved = reopened
        .seat_model_selection(None, seat)
        .await
        .unwrap()
        .selection;
    assert_eq!(saved.current, Some(target.clone()));
    let duplicate = reopened
        .send_to_seat(host_model_message(seat, first))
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
        .send_to_seat(host_model_message(seat, next))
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
        steer_busy: false,
        seat,
        message: Message::from_text(Role::User, "Hello"),
        execution: SeatMessageExecution {
            run,
            work: None,
            max_output_tokens: Some(32),
        },
    }
}

#[tokio::test]
async fn unselected_seat_keeps_the_model_it_started_on() {
    let root = tempfile::tempdir().unwrap();
    let provider = Arc::new(ScriptedProvider::new(vec![text_turn("Done")]));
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
    // The first signed-in route is where a seat that chose nothing starts.
    settings.route_summaries = ["route-b", "route-a"].map(crate::signed_in).into();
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
    let selected = Some(on("route-b"));
    assert_eq!(
        runtime
            .seat_model_selection(project, seat)
            .await
            .unwrap()
            .selection
            .current,
        selected
    );

    settings.route_summaries.reverse();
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

#[tokio::test]
async fn unavailable_provider_settings_block_saved_explicit_sentinel_route() {
    let root = tempfile::tempdir().unwrap();
    let provider = Arc::new(ScriptedProvider::new(vec![text_turn("Done")]));
    let (routes, providers) = crate::scripted_registry(
        "seat-model-selection",
        "scripted",
        "scripted",
        provider.clone(),
    );
    let runtime = Runtime::open_with_providers(root.path(), routes, providers)
        .await
        .unwrap();
    runtime
        .set_initial_host_provider_route_settings(HostProviderRouteSettings {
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
            vec![Message::from_text(Role::User, text)],
            Some(32),
            None,
        )
        .await
}

/// An account's choice as saved: on the account's own model, here named like the account.
fn on(account: &str) -> SeatModelRoute {
    SeatModelRoute {
        model: account.into(),
        ..SeatModelRoute::new(account).unwrap()
    }
}
