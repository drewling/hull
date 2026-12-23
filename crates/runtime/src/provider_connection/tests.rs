use super::*;
use crate::host_provider_routes_path;
use std::{fs, sync::Arc};

#[test]
fn signed_out_alias_recovers_through_its_base_profile() {
    let directory = tempfile::tempdir().unwrap();
    fs::write(host_provider_routes_path(directory.path()), r#"{"default_route":"alias","routes":[{"id":"base","provider_id":"openai-base","provider":"openai","endpoint":"https://api.openai.com/v1","model":"test-base","auth":"openai_siwc"},{"id":"alias","provider_id":"openai-alias","provider":"openai","endpoint":"https://api.openai.com/v1","model":"test-other","auth":"openai_siwc","credential_route":"base"}]}"#).unwrap();
    let auth = directory.path().join("provider-auth.json");
    fs::write(
        &auth,
        r#"{"version":1,"profiles":{"base":{"provider":"openai","credential_ref":"opaque-ref"}}}"#,
    )
    .unwrap();
    let before = load_host_provider_routes(directory.path())
        .unwrap()
        .settings();
    assert!(matches!(
        before.provider_recovery_status(),
        ProviderRecoveryStatus::Configured { .. }
    ));
    fs::remove_file(auth).unwrap();
    let after = load_host_provider_routes(directory.path())
        .unwrap()
        .settings();
    assert!(
        matches!(after.provider_recovery_status(), ProviderRecoveryStatus::CredentialsMissing { route_id, .. } if route_id == RouteId::from("base"))
    );
    let profiles = configured_oauth_profiles(directory.path()).unwrap();
    assert_eq!(profiles.len(), 1);
    assert_eq!(profiles[0].route_id, "base");
}

#[tokio::test]
async fn route_retry_keeps_unrelated_provider_config_edits() {
    let directory = tempfile::tempdir().unwrap();
    let data_dir = directory.path().join("data");
    fs::create_dir_all(&data_dir).unwrap();
    initialize_host_provider_routes(&data_dir).unwrap();
    let path = host_provider_routes_path(&data_dir);
    let mut edited: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    edited["routes"][0]["model"] = serde_json::Value::String("edited-model".to_owned());
    fs::write(&path, serde_json::to_vec(&edited).unwrap()).unwrap();
    fs::write(
        data_dir.join("provider-auth.json"),
        r#"{"version":1,"profiles":{"anthropic_subscription_oauth":{"provider":"anthropic","credential_ref":"opaque-ref"}}}"#,
    )
    .unwrap();
    let runtime = Runtime::new_with_tools(
        crate::Store::open(directory.path().join("store.sqlite")).unwrap(),
        directory.path().join("artifacts"),
        None,
        Vec::new(),
        Vec::new(),
        Vec::new(),
        None,
    )
    .unwrap();

    let anthropic = RouteId::from("anthropic_subscription_oauth");
    let settings = runtime
        .retry_provider_routes_locked(&data_dir, &anthropic, Some(RouteId::from("openai_siwc")))
        .unwrap();

    let saved: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    assert_eq!(settings.default_route, Some(anthropic));
    assert_eq!(saved["routes"][0]["model"], "edited-model");
    runtime.shutdown(crate::ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn keyless_catalog_http_statuses_distinguish_denials_from_missing_endpoint() {
    use std::{
        io::{Read, Write},
        net::TcpListener,
    };

    for (status, expected_refusal) in [(401, true), (403, true), (404, false)] {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint = format!("http://{}/v1", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            let mut request = Vec::new();
            let mut chunk = [0; 4096];
            while !request.windows(4).any(|bytes| bytes == b"\r\n\r\n") {
                let count = socket.read(&mut chunk).unwrap();
                assert!(count > 0, "request ended before headers");
                request.extend_from_slice(&chunk[..count]);
            }
            let request = String::from_utf8_lossy(&request);
            assert!(request.starts_with("GET /v1/models "));
            assert!(!request.to_lowercase().contains("authorization:"));
            write!(
                socket,
                "HTTP/1.1 {status} Error\r\ncontent-length: 0\r\nconnection: close\r\n\r\n"
            )
            .unwrap();
        });
        let directory = tempfile::tempdir().unwrap();
        let config = serde_json::json!({"default_route":"a","routes":[
            {"id":"a","provider_id":"local-a","provider":"chat_completions","preset":"lmstudio","endpoint":endpoint,"model":"model-a"}
        ]});
        fs::write(
            host_provider_routes_path(directory.path()),
            serde_json::to_vec(&config).unwrap(),
        )
        .unwrap();
        let runtime = Runtime::open_local(directory.path()).await.unwrap();
        runtime
            .refresh_host_provider_routes(directory.path())
            .unwrap();
        let result = runtime
            .discover_route_models(
                RouteId::from("a"),
                tokio_util::sync::CancellationToken::new(),
            )
            .await
            .unwrap();
        assert_eq!(result.refused, expected_refusal, "HTTP {status}");
        assert!(
            matches!(result.outcome, crate::RouteModelDiscovery::Failed { retryable, .. } if retryable != expected_refusal),
            "HTTP {status}"
        );
        runtime.shutdown(crate::ShutdownMode::Drain).await.unwrap();
        server.join().unwrap();
    }
}

#[tokio::test]
async fn disabled_route_never_discovers_models() {
    let directory = tempfile::tempdir().unwrap();
    let config = serde_json::json!({"default_route":"disabled","routes":[
        {"id":"disabled","provider_id":"disabled","provider":"chat_completions","preset":"lmstudio","endpoint":"http://127.0.0.1:9/v1","model":"model","enabled":false}
    ]});
    fs::write(
        host_provider_routes_path(directory.path()),
        serde_json::to_vec(&config).unwrap(),
    )
    .unwrap();
    let runtime = Runtime::open_local(directory.path()).await.unwrap();
    runtime
        .refresh_host_provider_routes(directory.path())
        .unwrap();

    let result = runtime
        .discover_route_models(
            RouteId::from("disabled"),
            tokio_util::sync::CancellationToken::new(),
        )
        .await
        .unwrap();

    assert!(matches!(
        result.outcome,
        crate::RouteModelDiscovery::Failed { ref reason, .. }
            if reason == &RuntimeError::SeatModelRouteUnavailable.to_string()
    ));
    runtime.shutdown(crate::ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn codex_refresh_403_requires_sign_in_without_refusing_catalog_request() {
    use hull_providers::ProviderError;

    let directory = tempfile::tempdir().unwrap();
    initialize_host_provider_routes(directory.path()).unwrap();
    let runtime = Runtime::open_local(directory.path()).await.unwrap();
    runtime
        .refresh_host_provider_routes(directory.path())
        .unwrap();
    let route = RouteId::from("openai_siwc");

    for (refresh, expected_refused, expected_authentication_required) in
        [(false, true, false), (true, false, true)]
    {
        let error = if refresh {
            ProviderError::oauth_refresh_error(403, None)
        } else {
            ProviderError::HttpResponse {
                status: 403,
                message: None,
                source: Box::new(ProviderError::Authentication),
            }
        };
        let provider =
            Arc::new(crate::testing::ScriptedProvider::new(vec![]).with_model_list_error(error));
        {
            let mut registry = runtime.inner.route_registry.write().unwrap();
            let provider_id = registry.routes.get(&route).unwrap().provider.clone();
            registry.providers.get_mut(&provider_id).unwrap().adapter = provider;
        }
        let result = runtime
            .discover_route_models(route.clone(), tokio_util::sync::CancellationToken::new())
            .await
            .unwrap();
        assert_eq!(result.refused, expected_refused);
        assert_eq!(
            result.authentication_required,
            expected_authentication_required
        );
        assert!(matches!(
            result.outcome,
            crate::RouteModelDiscovery::Failed { .. }
        ));
    }

    runtime.shutdown(crate::ShutdownMode::Drain).await.unwrap();
}

async fn concurrent_fixture(
    directory: &std::path::Path,
) -> (
    Runtime,
    std::path::PathBuf,
    HostProviderRouteSettings,
    hull_core::ProjectId,
    hull_core::SeatId,
) {
    let data_dir = directory.join("data");
    fs::create_dir_all(&data_dir).unwrap();
    let document = serde_json::json!({"default_route":"unusable","routes":[
        {"id":"base","provider_id":"openai-base","provider":"openai","endpoint":"https://api.openai.com/v1","model":hull_providers::DEFAULT_OPENAI_MODEL},
        {"id":"anthropic","provider_id":"anthropic-base","provider":"anthropic","endpoint":"https://api.anthropic.com","model":hull_providers::DEFAULT_ANTHROPIC_MODEL,"auth":"anthropic_subscription_oauth"},
        {"id":"unusable","provider_id":"anthropic-unavailable","provider":"anthropic","endpoint":"https://api.anthropic.com","model":hull_providers::DEFAULT_ANTHROPIC_MODEL,"auth":"anthropic_subscription_oauth"}
    ]});
    fs::write(
        host_provider_routes_path(&data_dir),
        serde_json::to_vec(&document).unwrap(),
    )
    .unwrap();
    fs::write(data_dir.join("provider-auth.json"), r#"{"version":1,"profiles":{"anthropic":{"provider":"anthropic","credential_ref":"opaque-ref"}}}"#).unwrap();
    let runtime = Runtime::new_with_tools(
        crate::Store::open(directory.join("store.sqlite")).unwrap(),
        directory.join("artifacts"),
        None,
        Vec::new(),
        Vec::new(),
        Vec::new(),
        None,
    )
    .unwrap();
    let settings = runtime.refresh_host_provider_routes(&data_dir).unwrap();
    let project = hull_core::ProjectId::new();
    let seat = hull_core::SeatId::new();
    runtime
        .create_project(project, "Concurrent".into(), directory.to_path_buf())
        .await
        .unwrap();
    runtime
        .create_seat(project, seat, "Builder".into(), "worker".into())
        .await
        .unwrap();
    (runtime, data_dir, settings, project, seat)
}

#[tokio::test]
async fn completed_save_does_not_replace_a_newer_unavailable_default() {
    let directory = tempfile::tempdir().unwrap();
    let (runtime, data_dir, _, _, _) = concurrent_fixture(directory.path()).await;
    let route = RouteId::from("anthropic");
    let profile = find_profile(&data_dir, &route).unwrap();
    let credential = hull_providers::CredentialRef::from("opaque-ref");
    let receipt = auth::begin_auth_receipt(&data_dir, &profile.route_id).unwrap();
    auth::set_credential_async(
        &data_dir,
        profile.provider,
        &profile.route_id,
        &credential,
        &receipt,
    )
    .await
    .unwrap();
    runtime
        .finish_reconnect(&data_dir, route, Some(RouteId::from("base")))
        .await
        .unwrap();
    assert_eq!(
        runtime
            .active_host_provider_route_settings()
            .unwrap()
            .unwrap()
            .default_route,
        Some(RouteId::from("unusable"))
    );
    let refreshed = runtime
        .retry_provider_routes_locked(
            &data_dir,
            &RouteId::from("anthropic"),
            Some(RouteId::from("base")),
        )
        .unwrap();
    assert_eq!(refreshed.default_route, Some(RouteId::from("unusable")));
    runtime.shutdown(crate::ShutdownMode::Drain).await.unwrap();
}

#[tokio::test(flavor = "current_thread")]
async fn concurrent_catalog_and_retry_default_writes_preserve_both_changes() {
    let directory = tempfile::tempdir().unwrap();
    let (runtime, data_dir, _, project, seat) = concurrent_fixture(directory.path()).await;
    let (ready_tx, ready_rx) = std::sync::mpsc::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    let holder = runtime.clone();
    let guard_thread = std::thread::spawn(move || {
        let _guard = holder.inner.provider_config_writes.lock().unwrap();
        ready_tx.send(()).unwrap();
        release_rx.recv().unwrap();
    });
    ready_rx
        .recv_timeout(std::time::Duration::from_secs(5))
        .unwrap();
    let catalog_runtime = runtime.clone();
    let catalog_dir = data_dir.clone();
    let catalog = tokio::spawn(async move {
        let model = hull_providers::models_for_provider("openai")
            .nth(1)
            .unwrap()
            .id
            .to_owned();
        let route = catalog_runtime
            .ensure_catalog_route_admitted(&catalog_dir, RouteId::from("base"), model, None)
            .await?;
        catalog_runtime
            .request_seat_model_change(
                project,
                seat,
                hull_core::SeatModelRoute {
                    route_id: route.as_str().to_owned(),
                    speed: None,
                },
            )
            .await
    });
    tokio::task::yield_now().await;
    let default_runtime = runtime.clone();
    let default_dir = data_dir.clone();
    let change_default = tokio::task::spawn_blocking(move || {
        let _guard = default_runtime.inner.provider_config_writes.lock().unwrap();
        default_runtime.retry_provider_routes_locked(
            &default_dir,
            &RouteId::from("anthropic"),
            Some(RouteId::from("unusable")),
        )
    });
    release_tx.send(()).unwrap();
    guard_thread.join().unwrap();
    catalog.await.unwrap().unwrap();
    change_default.await.unwrap().unwrap();
    let settings = runtime
        .active_host_provider_route_settings()
        .unwrap()
        .unwrap();
    assert_eq!(settings.default_route, Some(RouteId::from("anthropic")));
    assert_eq!(settings.route_summaries.len(), 4);
    let selection = runtime.seat_model_selection(project, seat).await.unwrap();
    assert!(
        matches!(selection.current_route, crate::SeatModelRouteStatus::Configured { ref model, .. } if model == hull_providers::models_for_provider("openai").nth(1).unwrap().id)
    );
    runtime.shutdown(crate::ShutdownMode::Drain).await.unwrap();
}
