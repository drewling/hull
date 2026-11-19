//! The ordinary CLI `/compact` command stays on its normal compaction path.

use super::*;
use hull_runtime::{
    HostProviderRouteSettings,
    testing::{ScriptedProvider, text_turn},
};
use tokio::sync::Notify;

fn compact_runtime(root: &Path, provider: &Arc<ScriptedProvider>) -> Runtime {
    write_compact_route_config(root);
    let runtime = Runtime::new(
        Store::open(root.join("hull.sqlite")).unwrap(),
        root.join("artifacts"),
        vec![route()],
        vec![ProviderRegistration {
            id: ProviderId::from("cli-test-provider"),
            name: "CLI compact test provider".into(),
            adapter: provider.clone(),
        }],
    )
    .unwrap();
    runtime
        .set_initial_host_provider_route_settings(HostProviderRouteSettings {
            default_route: Some(RouteId::from("cli-test-route")),
            configured_routes: vec![RouteId::from("cli-test-route")],
            ..HostProviderRouteSettings::default()
        })
        .unwrap();
    runtime
}

fn write_compact_route_config(root: &Path) {
    fs::create_dir_all(root).unwrap();
    fs::write(
        root.join("provider-routes.json"),
        br#"{"default_route":"cli-test-route","routes":[{"id":"cli-test-route","provider_id":"cli-test-provider","provider":"openai","endpoint":"https://example.invalid/v1","model":"cli-test-model","auth":"api_key"}]}"#,
    )
    .unwrap();
}

async fn send(
    runtime: &Runtime,
    project: ProjectId,
    root: &Path,
    seat: SeatId,
    message: &str,
    route_override: Option<&str>,
) -> Result<serde_json::Value, String> {
    let mut arguments = vec!["seat".to_owned(), seat.to_string(), "send".to_owned()];
    if let Some(route) = route_override {
        arguments.extend(["--route".to_owned(), route.to_owned()]);
    }
    arguments.push(message.to_owned());
    arguments.push("--json".to_owned());
    let request = parse_args(&arguments).map_err(|error| error.to_string())?;
    cli::execute(runtime, project, &root.join("artifacts"), &request.command)
        .await
        .map_err(|error| error.to_string())
}

#[tokio::test]
async fn cli_compact_runs_the_normal_compaction_command() {
    let directory = TempDir::new().unwrap();
    let data_dir = directory.path().join("hull-data");
    let provider = Arc::new(
        ScriptedProvider::new(vec![text_turn(
            "Objective: retain the decision and next action.",
        )])
        .with_input_tokens(1),
    );
    let project = ProjectId::new();
    let seat = SeatId::new();
    let runtime = compact_runtime(&data_dir, &provider);
    runtime
        .create_project(
            CommandId::new(),
            project,
            "Compact CLI acceptance".into(),
            directory.path().to_path_buf(),
        )
        .await
        .unwrap();
    runtime
        .create_seat(
            CommandId::new(),
            project,
            seat,
            "Builder".into(),
            "implementer".into(),
        )
        .await
        .unwrap();
    send(
        &runtime,
        project,
        &data_dir,
        seat,
        "Record the decision and next action.",
        Some("cli-test-route"),
    )
    .await
    .unwrap();
    assert_eq!(provider.request_count(), 1);

    let compacted = send(
        &runtime,
        project,
        &data_dir,
        seat,
        "/compact Keep the exact decision and next action.",
        None,
    )
    .await
    .unwrap();
    assert!(compacted["compacted"].as_bool().unwrap());
    assert!(compacted["command_id"].as_str().is_some());
    assert_eq!(provider.request_count(), 2);

    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

fn two_route_compact_runtime(
    root: &Path,
    default_provider: &Arc<ScriptedProvider>,
    selected_provider: &Arc<ScriptedProvider>,
) -> Runtime {
    fs::create_dir_all(root).unwrap();
    fs::write(
        root.join("provider-routes.json"),
        br#"{"default_route":"cli-default-route","routes":[{"id":"cli-default-route","provider_id":"cli-default-provider","provider":"openai","endpoint":"https://example.invalid/v1","model":"default-model","auth":"api_key"},{"id":"cli-seat-route","provider_id":"cli-seat-provider","provider":"openai","endpoint":"https://example.invalid/v1","model":"seat-model","auth":"api_key"}]}"#,
    )
    .unwrap();
    let default_route = Route::new(
        RouteId::from("cli-default-route"),
        ProviderId::from("cli-default-provider"),
        "https://example.invalid/v1",
        "default-model",
        None,
    );
    let selected_route = Route::new(
        RouteId::from("cli-seat-route"),
        ProviderId::from("cli-seat-provider"),
        "https://example.invalid/v1",
        "seat-model",
        None,
    );
    let runtime = Runtime::new(
        Store::open(root.join("hull.sqlite")).unwrap(),
        root.join("artifacts"),
        vec![default_route, selected_route],
        vec![
            ProviderRegistration {
                id: ProviderId::from("cli-default-provider"),
                name: "CLI default provider".into(),
                adapter: default_provider.clone(),
            },
            ProviderRegistration {
                id: ProviderId::from("cli-seat-provider"),
                name: "CLI selected provider".into(),
                adapter: selected_provider.clone(),
            },
        ],
    )
    .unwrap();
    runtime
        .set_initial_host_provider_route_settings(HostProviderRouteSettings {
            default_route: Some(RouteId::from("cli-default-route")),
            configured_routes: vec![
                RouteId::from("cli-default-route"),
                RouteId::from("cli-seat-route"),
            ],
            ..HostProviderRouteSettings::default()
        })
        .unwrap();
    runtime
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "Exercise saved-route, explicit-override, and unavailable-route behavior through CLI actions."
)]
async fn compact_uses_the_saved_route_and_does_not_fall_back_if_it_disappears() {
    let directory = TempDir::new().unwrap();
    let data_dir = directory.path().join("hull-data");
    let started = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let default_provider = Arc::new(
        ScriptedProvider::new(vec![text_turn("Conversation recorded.")])
            .with_input_tokens(1)
            .with_gate(started.clone(), release.clone()),
    );
    let selected_provider = Arc::new(
        ScriptedProvider::new(vec![text_turn("Keep the selected route's summary.")])
            .with_input_tokens(1),
    );
    let runtime = two_route_compact_runtime(&data_dir, &default_provider, &selected_provider);
    let project = ProjectId::new();
    let seat = SeatId::new();
    runtime
        .create_project(
            CommandId::new(),
            project,
            "Compact selected route".into(),
            directory.path().to_path_buf(),
        )
        .await
        .unwrap();
    runtime
        .create_seat(
            CommandId::new(),
            project,
            seat,
            "Builder".into(),
            "implementer".into(),
        )
        .await
        .unwrap();
    let selection = runtime.seat_model_selection(project, seat).await.unwrap();
    assert_eq!(
        selection.selection.current,
        hull_core::SeatModelTarget::Explicit(
            hull_core::SeatModelRoute::new("cli-default-route").unwrap(),
        )
    );
    let active_runtime = runtime.clone();
    let active_data_dir = data_dir.clone();
    let active = tokio::spawn(async move {
        send(
            &active_runtime,
            project,
            &active_data_dir,
            seat,
            "Record a conversation before compacting.",
            None,
        )
        .await
    });
    tokio::time::timeout(std::time::Duration::from_secs(5), started.notified())
        .await
        .unwrap();
    let pending_target = hull_core::SeatModelTarget::Explicit(
        hull_core::SeatModelRoute::new("cli-seat-route").unwrap(),
    );
    let pending = runtime
        .request_seat_model_change(
            project,
            seat,
            selection.selection.revision,
            pending_target.clone(),
        )
        .await
        .unwrap();
    assert_eq!(pending.current, selection.selection.current);
    assert_eq!(pending.pending, Some(pending_target.clone()));
    release.notify_one();
    active.await.unwrap().unwrap();
    assert_eq!(default_provider.request_count(), 1);

    send(
        &runtime,
        project,
        &data_dir,
        seat,
        "/compact Keep the selected route in use.",
        None,
    )
    .await
    .unwrap();

    assert_eq!(default_provider.request_count(), 1);
    assert_eq!(selected_provider.request_count(), 1);
    assert_eq!(
        runtime
            .seat_model_selection(project, seat)
            .await
            .unwrap()
            .selection
            .pending,
        Some(pending_target.clone()),
        "compaction does not consume a pending next-turn selection"
    );
    let override_runtime = runtime.clone();
    let override_data_dir = data_dir.clone();
    let override_compaction = tokio::spawn(async move {
        send(
            &override_runtime,
            project,
            &override_data_dir,
            seat,
            "/compact Use the explicit route override.",
            Some("cli-default-route"),
        )
        .await
    });
    tokio::time::timeout(std::time::Duration::from_secs(5), started.notified())
        .await
        .unwrap();
    release.notify_one();
    override_compaction.await.unwrap().unwrap();
    assert_eq!(default_provider.request_count(), 2);
    assert_eq!(selected_provider.request_count(), 1);
    fs::write(
        data_dir.join("provider-routes.json"),
        br#"{"default_route":"cli-default-route","routes":[{"id":"cli-default-route","provider_id":"cli-default-provider","provider":"openai","endpoint":"https://example.invalid/v1","model":"default-model","auth":"api_key"}]}"#,
    )
    .unwrap();
    runtime.refresh_host_provider_routes(&data_dir).unwrap();
    let error = send(
        &runtime,
        project,
        &data_dir,
        seat,
        "/compact Preserve the saved selection.",
        None,
    )
    .await
    .expect_err("compaction must not switch to the host default");
    assert!(error.contains("selected route is unavailable"));
    assert_eq!(default_provider.request_count(), 2);
    assert_eq!(selected_provider.request_count(), 1);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
