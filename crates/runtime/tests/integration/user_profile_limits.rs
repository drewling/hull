use std::sync::Arc;

use hull_core::{EventId, Timestamp, USER_PROFILE_MAX_BYTES};
use hull_providers::{ProviderEvent, ProviderId, Route, RouteId};
use hull_runtime::{
    ProviderRegistration, Runtime, RuntimeError, ShutdownMode,
    testing::{ScriptedProvider, tool_turn},
};
use hull_store::Store;
use tokio_util::sync::CancellationToken;

#[tokio::test]
async fn profile_rewrite_rejects_oversized_output_without_publishing() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path().join("store.sqlite")).unwrap();
    store
        .edit_user_profile(
            0,
            "Original profile".into(),
            EventId::new(),
            Timestamp::now(),
        )
        .unwrap();
    let provider = Arc::new(ScriptedProvider::new(vec![vec![
        Ok(ProviderEvent::TextDelta(
            "a".repeat(USER_PROFILE_MAX_BYTES / 2),
        )),
        Ok(ProviderEvent::TextDelta(
            "b".repeat(USER_PROFILE_MAX_BYTES / 2 + 1),
        )),
        Ok(ProviderEvent::Completed),
    ]]));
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
    assert!(matches!(
        runtime
            .rewrite_user_profile(route_id, CancellationToken::new())
            .await,
        Err(RuntimeError::ProviderOutputLimitExceeded)
    ));
    assert_eq!(
        runtime.user_profile().await.unwrap().text,
        "Original profile"
    );
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn profile_rewrite_rejects_a_tool_proposal_without_dispatch_or_publication() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path().join("store.sqlite")).unwrap();
    store
        .edit_user_profile(
            0,
            "Original profile".into(),
            EventId::new(),
            Timestamp::now(),
        )
        .unwrap();
    let provider = Arc::new(ScriptedProvider::new(vec![tool_turn(
        "call-1",
        "host.shell",
        serde_json::json!({"command":"exit 1"}),
    )]));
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
            adapter: provider.clone(),
        }],
    )
    .unwrap();
    assert!(matches!(
        runtime
            .rewrite_user_profile(route_id, CancellationToken::new())
            .await,
        Err(RuntimeError::InvalidUserModelRewriteOutput)
    ));
    assert_eq!(
        runtime.user_profile().await.unwrap().text,
        "Original profile"
    );
    assert_eq!(provider.request_count(), 1);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
