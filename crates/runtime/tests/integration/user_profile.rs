use std::sync::Arc;

use hull_providers::{ProviderEvent, ProviderId, Route, RouteId};
use hull_runtime::{ProviderRegistration, Runtime, ShutdownMode, testing::ScriptedProvider};
use hull_store::Store;
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

#[tokio::test]
async fn reset_before_rewrite_is_a_noop_without_provider_call() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path().join("hull.sqlite")).unwrap();
    super::profile_cadence::seed_profile(&store, root.path(), "Original preference");
    drop(store);
    let provider = Arc::new(ScriptedProvider::new(vec![vec![
        Ok(ProviderEvent::TextDelta(
            "Unexpected generic profile".into(),
        )),
        Ok(ProviderEvent::Completed),
    ]]));
    let route_id = RouteId::from("profile");
    let provider_id = ProviderId::from("profile-test");
    let runtime = Runtime::open_with_providers(
        root.path(),
        vec![Route::new(
            route_id.clone(),
            provider_id.clone(),
            "https://example.invalid",
            "profile-model",
            None,
        )],
        vec![ProviderRegistration {
            id: provider_id,
            name: "scripted".into(),
            adapter: provider.clone(),
        }],
    )
    .await
    .unwrap();
    let revision = runtime.user_profile().await.unwrap().revision;
    runtime.reset_user_profile(revision).await.unwrap();
    runtime
        .rewrite_user_profile(route_id, CancellationToken::new())
        .await
        .unwrap();
    assert!(runtime.user_profile().await.unwrap().text.is_empty());
    assert_eq!(provider.request_count(), 0);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn profile_rewrite_uses_one_tool_free_call_without_a_chat_run() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path().join("hull.sqlite")).unwrap();
    super::profile_cadence::seed_profile(&store, root.path(), "Prefer careful releases");
    drop(store);
    let provider = Arc::new(ScriptedProvider::new(vec![vec![
        Ok(ProviderEvent::TextDelta("Prefers careful releases.".into())),
        Ok(ProviderEvent::Completed),
    ]]));
    let route_id = RouteId::from("profile");
    let provider_id = ProviderId::from("profile-test");
    let runtime = Runtime::open_with_providers(
        root.path(),
        vec![Route::new(
            route_id.clone(),
            provider_id.clone(),
            "https://example.invalid",
            "profile-model",
            None,
        )],
        vec![ProviderRegistration {
            id: provider_id,
            name: "scripted".into(),
            adapter: provider.clone(),
        }],
    )
    .await
    .unwrap();
    runtime
        .rewrite_user_profile(route_id, CancellationToken::new())
        .await
        .unwrap();
    let profile = runtime.user_profile().await.unwrap();
    assert_eq!(profile.text, "Prefers careful releases.");
    assert!(!profile.rewrite_required);
    assert_eq!(provider.request_count(), 1);
    provider.requests(|requests| {
        assert!(requests[0].tools.is_empty());
        assert_eq!(requests[0].max_output_tokens, Some(2048));
    });
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    let connection = rusqlite::Connection::open(root.path().join("hull.sqlite")).unwrap();
    let runs: i64 = connection
        .query_row("SELECT COUNT(*) FROM runs", [], |row| row.get(0))
        .unwrap();
    assert_eq!(runs, 0, "a profile rewrite must not create a fake chat run");
}

#[tokio::test]
async fn pausing_learning_during_rewrite_rejects_stale_publication() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path().join("hull.sqlite")).unwrap();
    super::profile_cadence::seed_profile(&store, root.path(), "Prefer careful releases");
    drop(store);
    let started = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let provider = Arc::new(
        ScriptedProvider::new(vec![vec![
            Ok(ProviderEvent::TextDelta("New profile".into())),
            Ok(ProviderEvent::Completed),
        ]])
        .with_gate(started.clone(), release.clone()),
    );
    let route_id = RouteId::from("profile");
    let provider_id = ProviderId::from("profile-test");
    let runtime = Runtime::open_with_providers(
        root.path(),
        vec![Route::new(
            route_id.clone(),
            provider_id.clone(),
            "https://example.invalid",
            "profile-model",
            None,
        )],
        vec![ProviderRegistration {
            id: provider_id,
            name: "scripted".into(),
            adapter: provider,
        }],
    )
    .await
    .unwrap();
    let running = runtime.clone();
    let task = tokio::spawn(async move {
        running
            .rewrite_user_profile(route_id, CancellationToken::new())
            .await
    });
    tokio::time::timeout(std::time::Duration::from_secs(5), started.notified())
        .await
        .unwrap();
    let revision = runtime.user_profile().await.unwrap().revision;
    runtime.set_profile_learning(revision, false).await.unwrap();
    release.notify_one();
    assert!(task.await.unwrap().is_err());
    let profile = runtime.user_profile().await.unwrap();
    assert_eq!(profile.text, "Prefer careful releases");
    assert!(!profile.learning_enabled);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
