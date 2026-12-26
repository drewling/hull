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
