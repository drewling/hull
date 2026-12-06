use std::sync::Arc;

use hull_providers::{ProviderEvent, ProviderId, Route, RouteId};
use hull_runtime::{ProviderRegistration, Runtime, ShutdownMode, testing::ScriptedProvider};
use hull_store::Store;
use tokio_util::sync::CancellationToken;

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
