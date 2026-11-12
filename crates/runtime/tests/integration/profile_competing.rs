use hull_core::{EventId, Timestamp};
use hull_providers::{ProviderId, Route, RouteId};
use hull_runtime::{
    ProviderRegistration, Runtime, RuntimeError, ShutdownMode,
    testing::{ScriptedProvider, text_turn},
};
use hull_store::Store;
use std::{sync::Arc, time::Duration};
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

#[tokio::test]
async fn competing_profile_rewrites_publish_only_one_revision() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path().join("store.sqlite")).unwrap();
    store
        .edit_user_profile(0, "Original".into(), EventId::new(), Timestamp::now())
        .unwrap();
    let started = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let provider = Arc::new(
        ScriptedProvider::new(vec![text_turn("First rewrite"), text_turn("Stale rewrite")])
            .with_gate(started.clone(), release.clone()),
    );
    let provider_id = ProviderId::from("competing-profile-provider");
    let route = RouteId::from("competing-profile-route");
    let runtime = Runtime::new(
        store,
        root.path().join("artifacts"),
        vec![Route::new(
            route.clone(),
            provider_id.clone(),
            "https://example.invalid",
            "scripted",
            None,
        )],
        vec![ProviderRegistration {
            id: provider_id,
            name: "scripted".into(),
            adapter: provider.clone(),
        }],
    )
    .unwrap();
    let first_runtime = runtime.clone();
    let first_route = route.clone();
    let first = tokio::spawn(async move {
        first_runtime
            .rewrite_user_profile(first_route, CancellationToken::new())
            .await
    });
    tokio::time::timeout(Duration::from_secs(5), started.notified())
        .await
        .unwrap();
    let second_runtime = runtime.clone();
    let second = tokio::spawn(async move {
        second_runtime
            .rewrite_user_profile(route, CancellationToken::new())
            .await
    });
    tokio::time::timeout(Duration::from_secs(5), started.notified())
        .await
        .unwrap();
    release.notify_one();
    tokio::time::timeout(Duration::from_secs(5), first)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    release.notify_one();
    let stale = tokio::time::timeout(Duration::from_secs(5), second)
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(
        stale,
        Err(RuntimeError::Store(
            hull_runtime::StoreError::RevisionConflict
        ))
    ));
    assert_eq!(runtime.user_profile().await.unwrap().text, "First rewrite");
    assert_eq!(provider.request_count(), 2);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
