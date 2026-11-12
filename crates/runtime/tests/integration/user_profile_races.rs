use hull_core::{EventId, Timestamp};
use hull_providers::{ProviderEvent, ProviderId, Route, RouteId};
use hull_runtime::{ProviderRegistration, Runtime, ShutdownMode, testing::ScriptedProvider};
use hull_store::Store;
use std::sync::Arc;
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

#[tokio::test]
async fn reset_during_rewrite_cannot_restore_forgotten_text() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path().join("store.sqlite")).unwrap();
    store
        .edit_user_profile(
            0,
            "Private preference".into(),
            EventId::new(),
            Timestamp::now(),
        )
        .unwrap();
    let started = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let provider = Arc::new(
        ScriptedProvider::new(vec![vec![
            Ok(ProviderEvent::TextDelta("Private preference".into())),
            Ok(ProviderEvent::Completed),
        ]])
        .with_gate(started.clone(), release.clone()),
    );
    let route_id = RouteId::from("profile");
    let provider_id = ProviderId::from("profile-test");
    let runtime = Runtime::new(
        store,
        root.path().join("artifacts"),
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
    runtime.reset_user_profile(revision).await.unwrap();
    release.notify_one();
    assert!(task.await.unwrap().is_err());
    let profile = runtime.user_profile().await.unwrap();
    assert!(profile.text.is_empty());
    assert!(profile.previous_text.is_none());
    assert!(profile.evidence.is_empty());
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
