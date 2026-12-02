use super::*;
use crate::host_provider_routes_path;
use std::fs;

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
        .retry_provider_routes(&data_dir, &anthropic, Some(RouteId::from("openai_siwc")))
        .await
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
    let route = RouteId::from("anthropic_subscription_oauth");
    let credential = hull_providers::CredentialRef::from("synthetic-private-reference");
    let path = data_dir.join("provider-auth.json");
    fs::write(&path, b"invalid metadata").unwrap();
    assert!(
        runtime
            .retry_provider_metadata(
                data_dir,
                &route,
                (
                    AuthProvider::Anthropic,
                    credential.clone(),
                    Some(RouteId::from("openai_siwc"))
                )
            )
            .await
            .is_err()
    );
    assert_eq!(fs::read(&path).unwrap(), b"invalid metadata");
    fs::remove_file(&path).unwrap();
    let outcome = runtime
        .retry_provider_metadata(
            data_dir,
            &route,
            (
                AuthProvider::Anthropic,
                credential.clone(),
                Some(RouteId::from("openai_siwc")),
            ),
        )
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
    runtime
        .retry_provider_metadata(
            data_dir,
            &route,
            (
                AuthProvider::Anthropic,
                newer,
                Some(RouteId::from("openai_siwc")),
            ),
        )
        .await
        .unwrap();
    runtime
        .retry_provider_metadata(
            data_dir,
            &route,
            (
                AuthProvider::Anthropic,
                credential.clone(),
                Some(RouteId::from("openai_siwc")),
            ),
        )
        .await
        .unwrap();
    assert_eq!(
        auth::route_credential_reference(data_dir, AuthProvider::Anthropic, route.as_str())
            .unwrap(),
        Some(credential.clone())
    );
    let saved = fs::read(&path).unwrap();
    assert!(
        runtime
            .retry_provider_metadata(
                data_dir,
                &route,
                (
                    AuthProvider::OpenAi,
                    credential.clone(),
                    Some(RouteId::from("openai_siwc"))
                )
            )
            .await
            .is_err()
    );
    assert_eq!(fs::read(&path).unwrap(), saved);
    let error = ProviderConnectionError::MetadataSave {
        provider: AuthProvider::Anthropic,
        credential,
        initial_default: Some(RouteId::from("openai_siwc")),
        source: Box::new(auth::AuthError::MetadataIo),
    };
    assert!(!format!("{error:?}").contains("synthetic-private-reference"));
    assert!(!error.to_string().contains("synthetic-private-reference"));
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
    let outcome = runtime
        .finish_provider_connection(
            &data_dir,
            RouteId::from("anthropic"),
            Some(RouteId::from("base")),
        )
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
        .retry_provider_routes(
            &data_dir,
            &RouteId::from("anthropic"),
            Some(RouteId::from("base")),
        )
        .await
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
    let change_default = tokio::spawn(async move {
        default_runtime
            .retry_provider_routes(
                &default_dir,
                &RouteId::from("anthropic"),
                Some(RouteId::from("unusable")),
            )
            .await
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
