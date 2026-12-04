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
async fn metadata_retry_saves_the_same_reference_without_sign_in() {
    let directory = tempfile::tempdir().unwrap();
    let data_dir = directory.path();
    initialize_host_provider_routes(data_dir).unwrap();
    let runtime = Runtime::open_local(data_dir).await.unwrap();
    runtime.refresh_host_provider_routes(data_dir).unwrap();
    let route = RouteId::from("anthropic_subscription_oauth");
    let credential = hull_providers::CredentialRef::from("synthetic-private-reference");
    let profile = find_profile(data_dir, &route).unwrap();
    let receipt = runtime
        .begin_reconnect(data_dir, route.clone(), &profile)
        .await
        .unwrap()
        .saved(credential.clone());
    let path = data_dir.join("provider-auth.json");
    fs::write(&path, b"invalid metadata").unwrap();
    assert!(
        runtime
            .retry_provider_metadata(data_dir, &route, receipt.clone())
            .await
            .is_err()
    );
    assert_eq!(fs::read(&path).unwrap(), b"invalid metadata");
    fs::remove_file(&path).unwrap();
    let outcome = runtime
        .retry_provider_metadata(data_dir, &route, receipt.clone())
        .await
        .unwrap();
    assert!(matches!(
        outcome,
        ProviderReconnectOutcome::SignInCompleted { .. }
    ));
    assert_eq!(
        runtime
            .active_host_provider_route_settings()
            .unwrap()
            .unwrap()
            .default_route,
        Some(route.clone())
    );
    assert_eq!(
        auth::route_credential_reference(data_dir, AuthProvider::Anthropic, route.as_str())
            .unwrap(),
        Some(credential.clone())
    );
    let newer = hull_providers::CredentialRef::from("newer-synthetic-reference");
    let newer_receipt = runtime
        .begin_reconnect(data_dir, route.clone(), &profile)
        .await
        .unwrap()
        .saved(newer.clone());
    runtime
        .retry_provider_metadata(data_dir, &route, newer_receipt)
        .await
        .unwrap();
    assert!(
        runtime
            .retry_provider_metadata(data_dir, &route, receipt.clone())
            .await
            .is_err()
    );
    assert_eq!(
        auth::route_credential_reference(data_dir, AuthProvider::Anthropic, route.as_str())
            .unwrap(),
        Some(newer)
    );
    let error = ProviderConnectionError::MetadataSave {
        provider: AuthProvider::Anthropic,
        credential,
        receipt,
        source: Box::new(auth::AuthError::MetadataIo),
    };
    assert!(!format!("{error:?}").contains("synthetic-private-reference"));
    assert!(!error.to_string().contains("synthetic-private-reference"));
    runtime.shutdown(crate::ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn saved_reconnect_refresh_failure_and_replay_never_clear_a_newer_refusal() {
    let directory = tempfile::tempdir().unwrap();
    let data_dir = directory.path();
    initialize_host_provider_routes(data_dir).unwrap();
    let runtime = Runtime::open_local(data_dir).await.unwrap();
    runtime.refresh_host_provider_routes(data_dir).unwrap();
    let route = RouteId::from("anthropic_subscription_oauth");
    let key = crate::seat_model::catalog_key(&runtime.route_registry_snapshot().unwrap(), &route)
        .unwrap();
    let gate = Arc::new(crate::seat_model::CatalogGate {
        admission: Arc::new(tokio::sync::Semaphore::new(1)),
        denial: std::sync::Mutex::new(Some(crate::seat_model::CatalogDenial::Provider)),
        recent: std::sync::Mutex::new(None),
    });
    runtime
        .inner
        .catalog_refusals
        .lock()
        .unwrap()
        .push((key, gate.clone()));
    let profile = find_profile(data_dir, &route).unwrap();
    let pending = runtime
        .begin_reconnect(data_dir, route.clone(), &profile)
        .await
        .unwrap();
    let credential = hull_providers::CredentialRef::from("synthetic-saved-reconnect");
    auth::set_credential_async(
        data_dir,
        profile.provider,
        &profile.route_id,
        &credential,
        &pending.auth,
    )
    .await
    .unwrap();
    let receipt = pending.saved(credential);
    let path = host_provider_routes_path(data_dir);
    let original = fs::read(&path).unwrap();
    fs::write(&path, b"invalid").unwrap();
    assert!(
        runtime
            .retry_saved_reconnect(data_dir, &receipt)
            .await
            .is_err()
    );
    assert!(*gate.denial.lock().unwrap() == Some(crate::seat_model::CatalogDenial::Provider));
    fs::write(&path, original).unwrap();
    runtime
        .retry_saved_reconnect(data_dir, &receipt)
        .await
        .unwrap();
    assert!(gate.denial.lock().unwrap().is_none());
    *gate.denial.lock().unwrap() = Some(crate::seat_model::CatalogDenial::Provider);
    assert!(
        runtime
            .retry_saved_reconnect(data_dir, &receipt)
            .await
            .is_err()
    );
    assert!(*gate.denial.lock().unwrap() == Some(crate::seat_model::CatalogDenial::Provider));
    runtime.shutdown(crate::ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn reconnect_to_new_identity_does_not_clear_a_denied_new_catalog() {
    let directory = tempfile::tempdir().unwrap();
    let data_dir = directory.path();
    initialize_host_provider_routes(data_dir).unwrap();
    let runtime = Runtime::open_local(data_dir).await.unwrap();
    runtime.refresh_host_provider_routes(data_dir).unwrap();
    let route = RouteId::from("anthropic_subscription_oauth");
    let profile = find_profile(data_dir, &route).unwrap();
    let pending = runtime
        .begin_reconnect(data_dir, route.clone(), &profile)
        .await
        .unwrap();
    let credential = hull_providers::CredentialRef::from("synthetic-new-identity");
    auth::set_credential_async(
        data_dir,
        profile.provider,
        &profile.route_id,
        &credential,
        &pending.auth,
    )
    .await
    .unwrap();
    let receipt = pending.saved(credential);
    let loaded = load_host_provider_routes(data_dir).unwrap();
    let identity = loaded
        .catalog_identities
        .iter()
        .find(|(id, _)| id == &route)
        .unwrap()
        .1
        .clone();
    let denied = Arc::new(crate::seat_model::CatalogGate {
        admission: Arc::new(tokio::sync::Semaphore::new(1)),
        denial: std::sync::Mutex::new(Some(crate::seat_model::CatalogDenial::Provider)),
        recent: std::sync::Mutex::new(None),
    });
    runtime.inner.catalog_refusals.lock().unwrap().push((
        crate::seat_model::CatalogKey::Host(identity),
        denied.clone(),
    ));
    assert!(
        !runtime
            .retry_saved_reconnect(data_dir, &receipt)
            .await
            .unwrap()
    );
    assert!(*denied.denial.lock().unwrap() == Some(crate::seat_model::CatalogDenial::Provider));
    let result = runtime
        .discover_route_models_identified(route, tokio_util::sync::CancellationToken::new())
        .await
        .unwrap()
        .outcome;
    assert!(matches!(
        result,
        crate::RouteModelDiscovery::Incomplete { models }
            if models.iter().any(|model| model.id == hull_providers::DEFAULT_ANTHROPIC_MODEL)
    ));
    assert!(*denied.denial.lock().unwrap() == Some(crate::seat_model::CatalogDenial::Provider));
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
            .discover_route_models_identified(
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
async fn builtin_catalog_survives_list_failures_without_repeating_refusals() {
    use hull_providers::{FailureKind, ProviderError};
    for status in [Some(401), Some(403), Some(404), None] {
        let directory = tempfile::tempdir().unwrap();
        initialize_host_provider_routes(directory.path()).unwrap();
        let runtime = Runtime::open_local(directory.path()).await.unwrap();
        runtime
            .refresh_host_provider_routes(directory.path())
            .unwrap();
        let route = RouteId::from("anthropic_subscription_oauth");
        let error = status.map_or(ProviderError::Protocol, |status| {
            ProviderError::HttpResponse {
                status,
                message: None,
                source: Box::new(ProviderError::with_source(
                    FailureKind::Other,
                    std::io::Error::other("fixture"),
                )),
            }
        });
        let provider =
            Arc::new(crate::testing::ScriptedProvider::new(vec![]).with_model_list_error(error));
        {
            let mut registry = runtime.inner.route_registry.write().unwrap();
            let provider_id = registry.routes.get(&route).unwrap().provider.clone();
            registry.providers.get_mut(&provider_id).unwrap().adapter = provider;
        }
        let result = runtime
            .discover_route_models_identified(
                route.clone(),
                tokio_util::sync::CancellationToken::new(),
            )
            .await
            .unwrap();
        assert_eq!(result.refused, matches!(status, Some(401 | 403)));
        assert!(
            matches!(result.outcome, crate::RouteModelDiscovery::Incomplete { models }
            if models.iter().any(|model| model.id == hull_providers::DEFAULT_ANTHROPIC_MODEL))
        );
        if result.refused {
            {
                let mut registry = runtime.inner.route_registry.write().unwrap();
                let provider_id = registry.routes.get(&route).unwrap().provider.clone();
                registry.providers.get_mut(&provider_id).unwrap().adapter = Arc::new(
                    crate::testing::ScriptedProvider::new(vec![]).with_model_list(
                        vec!["unexpected".into()],
                        hull_providers::ModelListCompleteness::Complete,
                    ),
                );
            }
            let again = runtime
                .discover_route_models_identified(route, tokio_util::sync::CancellationToken::new())
                .await
                .unwrap();
            assert!(again.refused);
            assert!(
                matches!(again.outcome, crate::RouteModelDiscovery::Incomplete { models }
                if models.iter().any(|model| model.id == hull_providers::DEFAULT_ANTHROPIC_MODEL))
            );
        }
        runtime.shutdown(crate::ShutdownMode::Drain).await.unwrap();
    }
}

#[tokio::test]
async fn incomplete_keyless_catalogs_refresh_and_complete_catalogs_are_cached() {
    for first_models in [vec![], vec!["partial".into()]] {
        let directory = tempfile::tempdir().unwrap();
        let config = serde_json::json!({"default_route":"local","routes":[
            {"id":"local","provider_id":"local","provider":"chat_completions","preset":"lmstudio","endpoint":"http://127.0.0.1:1234/v1","model":"model-a"}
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
        let route = RouteId::from("local");
        {
            let mut registry = runtime.inner.route_registry.write().unwrap();
            let provider = registry.routes.get(&route).unwrap().provider.clone();
            registry.providers.get_mut(&provider).unwrap().adapter = Arc::new(
                crate::testing::ScriptedProvider::new(vec![]).with_model_list(
                    first_models,
                    hull_providers::ModelListCompleteness::Incomplete,
                ),
            );
        }
        let first = runtime
            .discover_route_models_identified(
                route.clone(),
                tokio_util::sync::CancellationToken::new(),
            )
            .await
            .unwrap();
        assert!(matches!(
            first.outcome,
            crate::RouteModelDiscovery::Incomplete { .. }
        ));
        {
            let mut registry = runtime.inner.route_registry.write().unwrap();
            let provider = registry.routes.get(&route).unwrap().provider.clone();
            registry.providers.get_mut(&provider).unwrap().adapter = Arc::new(
                crate::testing::ScriptedProvider::new(vec![]).with_model_list(
                    vec!["fresh".into()],
                    hull_providers::ModelListCompleteness::Complete,
                ),
            );
        }
        let refreshed = runtime
            .discover_route_models_identified(
                route.clone(),
                tokio_util::sync::CancellationToken::new(),
            )
            .await
            .unwrap();
        assert!(!refreshed.cached);
        assert!(
            matches!(refreshed.outcome, crate::RouteModelDiscovery::Complete { models } if models.iter().any(|model| model.id == "fresh"))
        );
        {
            let mut registry = runtime.inner.route_registry.write().unwrap();
            let provider = registry.routes.get(&route).unwrap().provider.clone();
            registry.providers.get_mut(&provider).unwrap().adapter = Arc::new(
                crate::testing::ScriptedProvider::new(vec![])
                    .with_model_list_error(hull_providers::ProviderError::Protocol),
            );
        }
        let cached = runtime
            .discover_route_models_identified(route, tokio_util::sync::CancellationToken::new())
            .await
            .unwrap();
        assert!(cached.cached);
        assert!(
            matches!(cached.outcome, crate::RouteModelDiscovery::Complete { models } if models.iter().any(|model| model.id == "fresh"))
        );
        runtime.shutdown(crate::ShutdownMode::Drain).await.unwrap();
    }
}

#[tokio::test]
async fn explicit_keychain_denial_blocks_repeated_catalog_access_without_provider_refusal() {
    let directory = tempfile::tempdir().unwrap();
    initialize_host_provider_routes(directory.path()).unwrap();
    let runtime = Runtime::open_local(directory.path()).await.unwrap();
    runtime
        .refresh_host_provider_routes(directory.path())
        .unwrap();
    let route = RouteId::from("anthropic_subscription_oauth");
    {
        let mut registry = runtime.inner.route_registry.write().unwrap();
        let provider = registry.routes.get(&route).unwrap().provider.clone();
        registry
            .catalog_identities
            .get_mut(&route)
            .unwrap()
            .credential = Some("opaque-profile-a".into());
        registry.providers.get_mut(&provider).unwrap().adapter = Arc::new(
            crate::testing::ScriptedProvider::new(vec![])
                .with_model_list_error(hull_providers::ProviderError::KeychainAccessDenied),
        );
    }
    let first = runtime
        .discover_route_models_identified(route.clone(), tokio_util::sync::CancellationToken::new())
        .await
        .unwrap();
    assert!(first.credential_denied && !first.refused && !first.built_in);
    assert!(matches!(
        first.outcome,
        crate::RouteModelDiscovery::Failed {
            retryable: false,
            ..
        }
    ));
    {
        let mut registry = runtime.inner.route_registry.write().unwrap();
        let provider = registry.routes.get(&route).unwrap().provider.clone();
        registry.providers.get_mut(&provider).unwrap().adapter = Arc::new(
            crate::testing::ScriptedProvider::new(vec![]).with_model_list(
                vec!["must-not-dispatch".into()],
                hull_providers::ModelListCompleteness::Complete,
            ),
        );
    }
    let again = runtime
        .discover_route_models_identified(route.clone(), tokio_util::sync::CancellationToken::new())
        .await
        .unwrap();
    assert!(again.credential_denied && !again.refused && !again.built_in);
    assert!(matches!(
        again.outcome,
        crate::RouteModelDiscovery::Failed {
            retryable: false,
            ..
        }
    ));
    {
        let mut registry = runtime.inner.route_registry.write().unwrap();
        registry
            .catalog_identities
            .get_mut(&route)
            .unwrap()
            .endpoint = "https://changed.example".to_owned();
    }
    let same_credential = runtime
        .discover_route_models_identified(route.clone(), tokio_util::sync::CancellationToken::new())
        .await
        .unwrap();
    assert!(same_credential.credential_denied && !same_credential.refused);
    {
        let mut registry = runtime.inner.route_registry.write().unwrap();
        registry
            .catalog_identities
            .get_mut(&route)
            .unwrap()
            .credential = Some("opaque-profile-b".into());
    }
    let changed = runtime
        .discover_route_models_identified(route, tokio_util::sync::CancellationToken::new())
        .await
        .unwrap();
    assert!(!changed.credential_denied);
    assert!(
        matches!(changed.outcome, crate::RouteModelDiscovery::Complete { models } if models.iter().any(|model| model.id == "must-not-dispatch"))
    );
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
    let mut pending = runtime
        .begin_reconnect(&data_dir, route, &profile)
        .await
        .unwrap();
    pending.initial_default = Some(RouteId::from("base"));
    let credential = hull_providers::CredentialRef::from("opaque-ref");
    auth::set_credential_async(
        &data_dir,
        profile.provider,
        &profile.route_id,
        &credential,
        &pending.auth,
    )
    .await
    .unwrap();
    let outcome = runtime
        .finish_provider_connection(&data_dir, pending.saved(credential))
        .await;
    assert!(matches!(
        outcome,
        ProviderReconnectOutcome::SignInCompleted { .. }
    ));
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
        catalog_runtime
            .request_catalog_model_change(
                &catalog_dir,
                crate::CatalogModelRequest {
                    project: Some(project),
                    seat,
                    expected_revision: 0,
                    source_route: RouteId::from("base"),
                    model: hull_providers::models_for_provider("openai")
                        .nth(1)
                        .unwrap()
                        .id
                        .to_owned(),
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

#[tokio::test]
async fn refresh_replaces_the_authoritative_route_snapshot() {
    let directory = tempfile::tempdir().unwrap();
    let data_dir = directory.path().join("data");
    fs::create_dir_all(&data_dir).unwrap();
    initialize_host_provider_routes(&data_dir).unwrap();
    let runtime = Runtime::new_with_tools(
        crate::Store::open(directory.path().join("store.sqlite")).unwrap(),
        directory.path().join("artifacts"),
        Vec::new(),
        Vec::new(),
        Vec::new(),
        None,
    )
    .unwrap();

    let first = runtime.refresh_host_provider_routes(&data_dir).unwrap();
    set_default_route(&data_dir, &RouteId::from("anthropic_subscription_oauth")).unwrap();
    let refreshed = runtime.refresh_host_provider_routes(&data_dir).unwrap();

    assert_ne!(first.default_route, refreshed.default_route);
    assert_eq!(
        runtime
            .active_host_provider_route_settings()
            .unwrap()
            .and_then(|settings| settings.default_route),
        refreshed.default_route
    );
    runtime.shutdown(crate::ShutdownMode::Drain).await.unwrap();
}
