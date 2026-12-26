use super::*;
use crate::{ShutdownMode, Store};

#[tokio::test]
async fn auto_compact_percent_defaults_persists_and_rejects_invalid_values() {
    let directory = tempfile::tempdir().unwrap();
    let data_dir = directory.path();
    let runtime = new_runtime(data_dir);

    assert_eq!(runtime.auto_compact_percent(), 90);
    crate::initialize_host_provider_routes(data_dir).unwrap();
    let path = crate::host_provider_routes_path(data_dir);
    let mut document: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    document["unrelated_setting"] = true.into();
    std::fs::write(&path, serde_json::to_vec_pretty(&document).unwrap()).unwrap();

    runtime.set_auto_compact_percent(data_dir, 85).unwrap();
    assert_eq!(runtime.auto_compact_percent(), 85);
    let saved: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(saved["auto_compact_percent"], 85);
    assert_eq!(saved["unrelated_setting"], true);

    let before_invalid_write = std::fs::read(&path).unwrap();
    assert!(matches!(
        runtime.set_auto_compact_percent(data_dir, 0),
        Err(HostProviderConfigError::Invalid)
    ));
    assert!(matches!(
        runtime.set_auto_compact_percent(data_dir, 101),
        Err(HostProviderConfigError::Invalid)
    ));
    assert_eq!(std::fs::read(&path).unwrap(), before_invalid_write);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();

    let reopened = new_runtime(data_dir);
    assert_eq!(reopened.auto_compact_percent(), 90);
    reopened.refresh_host_provider_routes(data_dir).unwrap();
    assert_eq!(reopened.auto_compact_percent(), 85);
    reopened.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn model_save_reports_refresh_failure_after_persisting_the_selection() {
    let directory = tempfile::tempdir().unwrap();
    let data_dir = directory.path();
    let path = crate::host_provider_routes_path(data_dir);
    let auth_path = data_dir.join("provider-auth.json");
    let base = hull_providers::RouteId::from("base");
    let original = br#"{"default_route":"base","routes":[{"id":"base","provider_id":"openai-primary","provider":"openai","endpoint":"https://api.openai.com/v1","model":"model-a","effort":"high","auth":"openai_siwc"}]}"#;
    std::fs::write(&path, original).unwrap();
    let runtime = new_runtime(data_dir);
    std::fs::write(&auth_path, b"{").unwrap();

    assert!(matches!(
        runtime.save_provider_models(data_dir, &base, &["model-a".into(), "model-b".into()]),
        Err(HostProviderConfigError::ModelsSavedRefreshFailed)
    ));
    let saved = std::fs::read(&path).unwrap();
    let document: serde_json::Value = serde_json::from_slice(&saved).unwrap();
    assert_eq!(document["routes"][0]["effort"], "high");
    assert!(document["routes"][1].get("effort").is_none());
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
    let mut editor = RouteEditor::open(data_dir).unwrap();
    let draft = ProviderRouteDraftHandle {
        provider: ProviderRouteSetupKind::OpenAiApiKey,
        endpoint: DEFAULT_OPENAI_API_ENDPOINT.to_owned(),
        api_key: Some(Arc::new(Secret::new("synthetic-api-key"))),
        model_ids: HashSet::from(["selected-model".to_owned()]),
        route_id: uuid::Uuid::now_v7().to_string(),
    };
    insert_draft_route(&mut editor, &draft, "selected-model").unwrap();
    let bytes = editor.prepare().unwrap();
    let reference = &hull_providers::CredentialRef::from(draft.route_id.as_str());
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
    let outcome = editor.write(&bytes);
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

#[tokio::test]
async fn editing_one_route_keeps_the_others_and_never_rewrites_an_unreadable_file() {
    let directory = tempfile::tempdir().unwrap();
    let data_dir = directory.path();
    let path = crate::host_provider_routes_path(data_dir);
    let document = r#"{"default_route":"a","routes":[
        {"id":"a","provider_id":"a","provider":"openai","endpoint":"https://api.openai.com/v1","model":"m","auth":"openai_siwc","connect_timeout_seconds":7},
        {"id":"b","provider_id":"b","provider":"chat_completions","preset":"ollama","model":"m","effort":"high","stream_idle_timeout_seconds":null}]}"#;
    std::fs::write(&path, document).unwrap();
    let runtime = new_runtime(data_dir);

    runtime.set_auto_compact_percent(data_dir, 80).unwrap();
    let saved: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    let mut expected: serde_json::Value = serde_json::from_str(document).unwrap();
    expected["auto_compact_percent"] = 80.into();
    assert_eq!(saved, expected);

    std::fs::write(&path, b"{").unwrap();
    assert!(runtime.set_auto_compact_percent(data_dir, 70).is_err());
    assert_eq!(std::fs::read(&path).unwrap(), b"{");
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn a_seats_effort_and_speed_are_its_own_and_survive_a_model_change() {
    let directory = tempfile::tempdir().unwrap();
    let data_dir = directory.path();
    let path = crate::host_provider_routes_path(data_dir);
    let document = r#"{"routes":[
        {"id":"a","provider_id":"a","provider":"chat_completions","preset":"ollama","model":"first","effort":"low"},
        {"id":"b","provider_id":"b","provider":"chat_completions","preset":"ollama","model":"second","effort":"high"}]}"#;
    std::fs::write(&path, document).unwrap();
    let runtime = new_runtime(data_dir);
    runtime.refresh_host_provider_routes(data_dir).unwrap();
    let (project, worker) = (hull_core::ProjectId::new(), hull_core::SeatId::new());
    runtime
        .create_project(project, "Effort".into(), data_dir.to_owned())
        .await
        .unwrap();
    runtime
        .create_seat(project, worker, "Worker".into(), "worker".into())
        .await
        .unwrap();
    let hull = runtime.hull_seat_id();
    let change = async |project: Option<hull_core::ProjectId>,
                        seat,
                        route: &str,
                        effort: Option<&str>,
                        speed: Option<&str>| {
        let target = hull_core::SeatModelRoute {
            route_id: route.into(),
            effort: effort.map(str::to_owned),
            speed: speed.map(str::to_owned),
        };
        let saved = runtime
            .request_seat_model_change(project, seat, target)
            .await
            .unwrap()
            .current
            .unwrap();
        (saved.route_id, saved.effort, saved.speed)
    };
    let own = |route: &str, effort: &str, speed: Option<&str>| {
        (
            route.to_owned(),
            Some(effort.to_owned()),
            speed.map(str::to_owned),
        )
    };

    assert_eq!(
        change(Some(project), worker, "a", None, None).await,
        own("a", "low", None)
    );
    assert_eq!(
        change(None, hull, "a", Some("medium"), Some("priority")).await,
        own("a", "medium", Some("priority"))
    );
    // Another model keeps both, whatever its route was configured with.
    assert_eq!(
        change(None, hull, "b", None, None).await,
        own("b", "medium", Some("priority"))
    );
    assert_eq!(
        change(None, hull, "b", Some(""), Some("")).await,
        own("b", "", None)
    );
    let other = runtime
        .seat_model_selection(project, worker)
        .await
        .unwrap()
        .selection
        .current
        .unwrap();
    assert_eq!(other.effort.as_deref(), Some("low"));
    assert_eq!(std::fs::read_to_string(&path).unwrap(), document);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
