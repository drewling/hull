use super::*;
use crate::{ShutdownMode, Store};

#[tokio::test]
async fn saving_provider_models_keeps_disabled_routes_for_saved_seats() {
    let directory = tempfile::tempdir().unwrap();
    let data_dir = directory.path();
    std::fs::write(crate::host_provider_routes_path(data_dir), r#"{"default_route":"base","routes":[{"id":"base","provider_id":"local","provider":"chat_completions","preset":"lmstudio","model":"model-a"},{"id":"old","provider_id":"old","provider":"chat_completions","preset":"lmstudio","credential_route":"base","model":"model-b"}]}"#).unwrap();
    let runtime = new_runtime(data_dir);
    let base = hull_providers::RouteId::from("base");
    runtime
        .save_provider_models(data_dir, &base, &["model-a".into(), "model-c".into()])
        .unwrap();
    let settings = runtime
        .active_host_provider_route_settings()
        .unwrap()
        .unwrap();
    assert!(
        settings
            .route_summaries
            .iter()
            .any(|route| route.id.as_str() == "old" && !route.enabled)
    );
    let saved = hull_core::SeatModelRoute::new("old").unwrap();
    assert!(matches!(
        crate::seat_model::resolve_target_status(
            &runtime.route_registry_snapshot().unwrap(),
            Some(&saved)
        ),
        crate::SeatModelRouteStatus::Unavailable {
            reason: crate::SeatModelUnavailableReason::RouteDisabled
        }
    ));
    assert!(
        settings
            .route_summaries
            .iter()
            .any(|route| route.model == "model-c" && route.enabled)
    );
    assert_eq!(settings.default_route.as_ref(), Some(&base));
    assert!(
        runtime
            .save_provider_models(data_dir, &base, &["model-c".into()])
            .is_err()
    );
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn model_save_reports_refresh_failure_after_persisting_the_selection() {
    let directory = tempfile::tempdir().unwrap();
    let data_dir = directory.path();
    let path = crate::host_provider_routes_path(data_dir);
    let auth_path = data_dir.join("provider-auth.json");
    let base = hull_providers::RouteId::from("base");
    let original = br#"{"default_route":"base","routes":[{"id":"base","provider_id":"openai-primary","provider":"openai","endpoint":"https://api.openai.com/v1","model":"model-a","auth":"openai_siwc"}]}"#;
    std::fs::write(&path, original).unwrap();
    let runtime = new_runtime(data_dir);
    std::fs::write(&auth_path, b"{").unwrap();

    assert!(matches!(
        runtime.save_provider_models(data_dir, &base, &["model-b".into()]),
        Err(HostProviderConfigError::Invalid)
    ));
    assert_eq!(std::fs::read(&path).unwrap(), original);
    assert!(matches!(
        runtime.save_provider_models(data_dir, &base, &["model-a".into(), "model-b".into()]),
        Err(HostProviderConfigError::ModelsSavedRefreshFailed)
    ));
    let saved = std::fs::read(&path).unwrap();
    std::fs::remove_file(&auth_path).unwrap();
    let settings = runtime.refresh_host_provider_routes(data_dir).unwrap();
    assert!(
        settings
            .route_summaries
            .iter()
            .any(|route| route.model == "model-b" && route.enabled)
    );
    assert_eq!(std::fs::read(&path).unwrap(), saved);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn provider_route_snapshot_keeps_ids_and_endpoints_opaque() {
    let directory = tempfile::tempdir().unwrap();
    let data_dir = directory.path();
    let runtime = Runtime::new_with_tools(
        Store::open(data_dir.join("store.sqlite")).unwrap(),
        data_dir.join("artifacts"),
        None,
        Vec::new(),
        Vec::new(),
        Vec::new(),
        None,
    )
    .unwrap();
    let model = hull_providers::DEFAULT_OPENAI_MODEL;
    let config = serde_json::json!({
        "future_root": {"kept": true},
        "default_route": "private-route-ref",
        "routes": [{
            "id": "private-route-ref",
            "provider_id": "private-provider-ref",
            "provider": "openai",
            "endpoint": "https://example.invalid/private",
            "model": model,
            "future_route": {"kept": true}
        }]
    });
    std::fs::write(
        crate::host_provider_routes_path(data_dir),
        serde_json::to_vec(&config).unwrap(),
    )
    .unwrap();

    let snapshot = runtime.provider_route_snapshot(data_dir).unwrap();

    assert_eq!(snapshot.routes.len(), 1);
    let route = snapshot.routes.first().expect("one configured route");
    assert_eq!(route.provider_name, "OpenAI");
    assert_eq!(route.display_name, "OpenAI 1");
    assert_eq!(route.model_id, model);
    assert!(route.is_default);
    assert_eq!(route.credential_mode, ProviderRouteCredentialMode::ApiKey);
    let diagnostic = format!("{snapshot:?}");
    assert!(!diagnostic.contains("private-route-ref"));
    assert!(!diagnostic.contains("private-provider-ref"));
    assert!(!diagnostic.contains("https://example.invalid/private"));
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn model_preview_works_without_a_provider_config_file() {
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
    };

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let response_body = r#"{"data":[{"id":"model-a"},{"id":"model-b"}]}"#;
    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut request = [0_u8; 4096];
        let _ = stream.read(&mut request).await.unwrap();
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            response_body.len(),
            response_body
        );
        stream.write_all(response.as_bytes()).await.unwrap();
    });
    let directory = tempfile::tempdir().unwrap();
    let data_dir = directory.path();
    crate::initialize_host_provider_routes(data_dir).unwrap();
    let runtime = new_runtime(data_dir);
    std::fs::remove_file(crate::host_provider_routes_path(data_dir)).unwrap();
    let endpoint = format!("http://127.0.0.1:{port}/v1");

    let outcome = runtime
        .preview_provider_route_models(
            ProviderRouteSetupInput {
                provider: ProviderRouteSetupKind::OpenAiCompatible,
                server_url: Some(endpoint.clone()),
                api_key: None,
            },
            CancellationToken::new(),
        )
        .await
        .unwrap();
    let ProviderRoutePreviewOutcome::Models(preview) = outcome else {
        panic!("synthetic model endpoint should return a model list");
    };
    assert_eq!(preview.model_ids, ["model-a", "model-b"]);
    assert_eq!(preview.completeness, ModelListCompleteness::Incomplete);
    let diagnostic = format!("{preview:?}");
    assert!(!diagnostic.contains(&endpoint));
    server.await.unwrap();
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn add_provider_route_does_not_create_a_missing_route_file() {
    let directory = tempfile::tempdir().unwrap();
    let data_dir = directory.path();
    let path = crate::host_provider_routes_path(data_dir);
    let runtime = new_runtime(data_dir);
    let snapshot = runtime.provider_route_snapshot(data_dir).unwrap();
    assert!(snapshot.routes.is_empty());
    assert!(!path.exists());

    let draft = preview_keyless_compatible_route(&runtime).await;
    let selected_model = draft.model_ids.iter().next().expect("one model").clone();
    assert!(matches!(
        runtime.add_provider_route(data_dir, &draft, &selected_model),
        Err(HostProviderConfigError::Invalid)
    ));
    assert!(!path.exists());
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn add_provider_route_fails_when_route_file_disappears() {
    let directory = tempfile::tempdir().unwrap();
    let data_dir = directory.path();
    crate::initialize_host_provider_routes(data_dir).unwrap();
    let path = crate::host_provider_routes_path(data_dir);
    let runtime = new_runtime(data_dir);
    let draft = preview_keyless_compatible_route(&runtime).await;
    std::fs::remove_file(&path).unwrap();
    let selected_model = draft.model_ids.iter().next().expect("one model").clone();

    assert!(matches!(
        runtime.add_provider_route(data_dir, &draft, &selected_model),
        Err(HostProviderConfigError::Invalid)
    ));
    assert!(!path.exists());
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn add_provider_route_preserves_a_file_created_after_missing_preview() {
    let directory = tempfile::tempdir().unwrap();
    let data_dir = directory.path();
    let path = crate::host_provider_routes_path(data_dir);
    let runtime = new_runtime(data_dir);
    let draft = preview_keyless_compatible_route(&runtime).await;
    crate::initialize_host_provider_routes(data_dir).unwrap();
    let before = std::fs::read(&path).unwrap();
    let selected_model = draft.model_ids.iter().next().expect("one model").clone();

    runtime
        .add_provider_route(data_dir, &draft, &selected_model)
        .unwrap();
    assert_ne!(std::fs::read(&path).unwrap(), before);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn add_provider_route_preserves_default_and_unknown_configuration() {
    let directory = tempfile::tempdir().unwrap();
    let data_dir = directory.path();
    crate::initialize_host_provider_routes(data_dir).unwrap();
    let path = crate::host_provider_routes_path(data_dir);
    let mut document: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    document["future_root"] = serde_json::json!({"kept": true});
    std::fs::write(&path, serde_json::to_vec_pretty(&document).unwrap()).unwrap();
    let runtime = new_runtime(data_dir);
    let draft = ProviderRouteDraftHandle {
        provider: ProviderRouteSetupKind::OpenAiCompatible,
        endpoint: "https://compatible.example/v1".to_owned(),
        api_key: None,
        model_ids: HashSet::from(["selected-model".to_owned()]),
        route_id: uuid::Uuid::now_v7().to_string(),
    };

    let snapshot = runtime
        .add_provider_route(data_dir, &draft, "selected-model")
        .unwrap();
    assert_eq!(snapshot.routes.len(), 3);
    assert_eq!(
        snapshot
            .routes
            .iter()
            .filter(|route| route.is_default)
            .count(),
        1
    );
    let added = snapshot
        .routes
        .iter()
        .find(|route| route.provider_name == "OpenAI-compatible")
        .expect("the new compatible route is listed");
    assert_eq!(added.display_name, "OpenAI-compatible 1");
    assert_eq!(added.model_id, "selected-model");
    assert_eq!(added.credential_mode, ProviderRouteCredentialMode::Keyless);

    let saved: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(saved["default_route"], "openai_siwc");
    assert_eq!(saved["future_root"]["kept"], true);
    assert_eq!(saved["routes"].as_array().unwrap().len(), 3);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn retry_provider_save_preserves_concurrent_changes_without_duplicate_routes() {
    let directory = tempfile::tempdir().unwrap();
    let data_dir = directory.path();
    crate::initialize_host_provider_routes(data_dir).unwrap();
    let path = crate::host_provider_routes_path(data_dir);
    let runtime = new_runtime(data_dir);
    let mut document: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    document["default_route"] = "anthropic_subscription_oauth".into();
    std::fs::write(&path, serde_json::to_vec_pretty(&document).unwrap()).unwrap();
    let draft = ProviderRouteDraftHandle {
        provider: ProviderRouteSetupKind::OpenAiCompatible,
        endpoint: "https://compatible.example/v1".to_owned(),
        api_key: None,
        model_ids: HashSet::from(["selected-model".to_owned()]),
        route_id: uuid::Uuid::now_v7().to_string(),
    };

    runtime
        .add_provider_route(data_dir, &draft, "selected-model")
        .unwrap();
    let mut edited: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    edited["external_change"] = true.into();
    let route = edited["routes"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|route| route["id"] == draft.route_id)
        .unwrap();
    route["model"] = "externally-edited-model".into();
    std::fs::write(&path, serde_json::to_vec_pretty(&edited).unwrap()).unwrap();
    runtime
        .add_provider_route(data_dir, &draft, "selected-model")
        .unwrap();
    let saved: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(saved["routes"].as_array().unwrap().len(), 3);
    assert_eq!(saved["default_route"], "anthropic_subscription_oauth");
    assert_eq!(saved["external_change"], true);
    let route = saved["routes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|route| route["id"] == draft.route_id)
        .unwrap();
    assert_eq!(route["model"], "externally-edited-model");
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[test]
fn route_add_clears_api_key_after_a_real_definitive_file_write_failure() {
    use std::os::unix::fs::PermissionsExt;

    let directory = tempfile::tempdir().unwrap();
    let data_dir = directory.path();
    crate::initialize_host_provider_routes(data_dir).unwrap();
    let (_file, document) = read_host_provider_route_document(data_dir)
        .unwrap()
        .unwrap();
    let draft = ProviderRouteDraftHandle {
        provider: ProviderRouteSetupKind::OpenAiApiKey,
        endpoint: DEFAULT_OPENAI_API_ENDPOINT.to_owned(),
        api_key: Some(Arc::new(Secret::new("synthetic-api-key"))),
        model_ids: HashSet::from(["selected-model".to_owned()]),
        route_id: uuid::Uuid::now_v7().to_string(),
    };
    let prepared = prepare_route_add(document, &draft, "selected-model").unwrap();
    let reference = prepared.credential_ref.as_ref().unwrap();
    let store = hull_providers::adapters::CredentialFileStore::new(data_dir);
    let observer = store.clone();
    store
        .set(reference, draft.api_key.as_ref().unwrap())
        .unwrap();
    let credentials = Some((store, reference.clone()));
    assert!(observer.contains(reference).unwrap());

    let data_dir_permissions = std::fs::metadata(data_dir).unwrap().permissions();
    let mut denied = data_dir_permissions.clone();
    denied.set_mode(0o500);
    std::fs::set_permissions(data_dir, denied).unwrap();
    let path = crate::host_provider_routes_path(data_dir);
    let outcome = crate::host_config::write_route_config_atomically(&path, &prepared.bytes);
    std::fs::set_permissions(data_dir, data_dir_permissions).unwrap();

    assert!(outcome.is_err());
    assert!(clear_route_add_credential(credentials));
    assert!(!observer.contains(reference).unwrap());
}

#[tokio::test]
async fn route_add_rejects_serialized_config_over_reader_limit_before_persisting_key() {
    let directory = tempfile::tempdir().unwrap();
    let data_dir = directory.path();
    crate::initialize_host_provider_routes(data_dir).unwrap();
    let path = crate::host_provider_routes_path(data_dir);
    let mut document: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    let base_size = serde_json::to_vec_pretty(&document).unwrap().len();
    let filler_length = crate::MAX_PROJECT_FILE_BYTES - base_size - 96;
    document["future_root"] = "x".repeat(filler_length).into();
    let before = serde_json::to_vec_pretty(&document).unwrap();
    assert!(before.len() <= crate::MAX_PROJECT_FILE_BYTES);
    assert!(before.len() + 200 > crate::MAX_PROJECT_FILE_BYTES);
    std::fs::write(&path, &before).unwrap();

    let runtime = new_runtime(data_dir);
    let draft = ProviderRouteDraftHandle {
        provider: ProviderRouteSetupKind::OpenAiApiKey,
        endpoint: DEFAULT_OPENAI_API_ENDPOINT.to_owned(),
        api_key: Some(Arc::new(Secret::new("synthetic-api-key"))),
        model_ids: HashSet::from(["selected-model".to_owned()]),
        route_id: uuid::Uuid::now_v7().to_string(),
    };
    let outcome = runtime.add_provider_route(data_dir, &draft, "selected-model");

    assert!(matches!(outcome, Err(HostProviderConfigError::Invalid)));
    assert_eq!(std::fs::read(&path).unwrap(), before);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[test]
fn setup_input_debug_redacts_server_url_and_api_key() {
    let input = ProviderRouteSetupInput {
        provider: ProviderRouteSetupKind::OpenAiCompatible,
        server_url: Some("https://user:private@example.invalid/v1?token=private".to_owned()),
        api_key: Some("synthetic-private-key".to_owned()),
    };
    let diagnostic = format!("{input:?}");
    assert!(!diagnostic.contains("example.invalid"));
    assert!(!diagnostic.contains("synthetic-private-key"));
    assert!(diagnostic.contains("[REDACTED]"));
}

#[tokio::test]
async fn changing_default_model_preserves_routes_and_refreshes_selection() {
    let directory = tempfile::tempdir().unwrap();
    let data_dir = directory.path();
    crate::initialize_host_provider_routes(data_dir).unwrap();
    let runtime = new_runtime(data_dir);
    let route = hull_providers::RouteId::from("anthropic_subscription_oauth");

    runtime
        .set_default_provider_route(data_dir, &route)
        .unwrap();
    let snapshot = runtime.provider_route_snapshot(data_dir).unwrap();
    assert!(
        snapshot
            .routes
            .iter()
            .any(|item| item.is_default && item.provider_name == "Anthropic")
    );
    assert_eq!(
        runtime
            .active_host_provider_route_settings()
            .unwrap()
            .unwrap()
            .default_route,
        Some(route)
    );
    assert!(
        runtime
            .set_default_provider_route(data_dir, &hull_providers::RouteId::from("missing"))
            .is_err()
    );
    assert!(
        runtime
            .provider_route_snapshot(data_dir)
            .unwrap()
            .routes
            .iter()
            .any(|item| item.is_default && item.provider_name == "Anthropic")
    );
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

async fn preview_keyless_compatible_route(runtime: &Runtime) -> ProviderRouteDraftHandle {
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
    };

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let response_body = r#"{"data":[{"id":"test-model"}]}"#;
    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut request = [0_u8; 4096];
        let _ = stream.read(&mut request).await.unwrap();
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            response_body.len(),
            response_body
        );
        stream.write_all(response.as_bytes()).await.unwrap();
    });
    let endpoint = format!("http://127.0.0.1:{port}/v1");
    let outcome = runtime
        .preview_provider_route_models(
            ProviderRouteSetupInput {
                provider: ProviderRouteSetupKind::OpenAiCompatible,
                server_url: Some(endpoint),
                api_key: None,
            },
            CancellationToken::new(),
        )
        .await
        .unwrap();
    server.await.unwrap();
    let ProviderRoutePreviewOutcome::Models(preview) = outcome else {
        panic!("synthetic model endpoint should return a model list");
    };
    assert_eq!(preview.model_ids, ["test-model"]);
    preview.handle
}

fn new_runtime(data_dir: &Path) -> Runtime {
    Runtime::new_with_tools(
        Store::open(data_dir.join("store.sqlite")).unwrap(),
        data_dir.join("artifacts"),
        None,
        Vec::new(),
        Vec::new(),
        Vec::new(),
        None,
    )
    .unwrap()
}
