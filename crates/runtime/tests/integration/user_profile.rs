use std::sync::Arc;

use hull_providers::{ProviderEvent, ProviderId, Route, RouteId};
use hull_runtime::{
    ProviderRegistration, Runtime, RuntimeError, ShutdownMode,
    testing::{ScriptedProvider, text_turn, tool_turn},
};
use hull_store::Store;
use tokio_util::sync::CancellationToken;

pub(super) async fn profile_runtime(
    root: &std::path::Path,
    provider: Arc<ScriptedProvider>,
) -> (Runtime, RouteId) {
    let route_id = RouteId::from("profile");
    let provider_id = ProviderId::from("profile-test");
    let runtime = Runtime::open_with_providers(
        root,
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
    (runtime, route_id)
}

#[tokio::test]
async fn profile_rewrite_uses_one_tool_free_call_without_a_chat_run() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path().join("hull.sqlite")).unwrap();
    super::profile_cadence::seed_profile(&store, root.path(), "Prefer careful releases");
    drop(store);
    let provider = Arc::new(ScriptedProvider::new(vec![text_turn(
        "Prefers careful releases.",
    )]));
    let (runtime, route_id) = profile_runtime(root.path(), provider.clone()).await;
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
async fn rejected_profile_rewrites_never_publish_or_dispatch_tools() {
    use hull_core::USER_PROFILE_MAX_BYTES;
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path().join("hull.sqlite")).unwrap();
    super::profile_cadence::seed_profile(&store, root.path(), "Original profile");
    drop(store);
    let provider = Arc::new(ScriptedProvider::new(vec![
        vec![
            Ok(ProviderEvent::TextDelta(
                "a".repeat(USER_PROFILE_MAX_BYTES / 2),
            )),
            Ok(ProviderEvent::TextDelta(
                "b".repeat(USER_PROFILE_MAX_BYTES / 2 + 1),
            )),
            Ok(ProviderEvent::Completed),
        ],
        tool_turn(
            "call-1",
            "host.shell",
            serde_json::json!({"command":"exit 1"}),
        ),
    ]));
    let (runtime, route) = profile_runtime(root.path(), provider.clone()).await;
    assert!(matches!(
        runtime
            .rewrite_user_profile(route.clone(), CancellationToken::new())
            .await,
        Err(RuntimeError::ProviderOutputLimitExceeded)
    ));
    assert_eq!(
        runtime.user_profile().await.unwrap().text,
        "Original profile"
    );
    assert!(matches!(
        runtime
            .rewrite_user_profile(route, CancellationToken::new())
            .await,
        Err(RuntimeError::InvalidUserModelRewriteOutput)
    ));
    assert_eq!(
        runtime.user_profile().await.unwrap().text,
        "Original profile"
    );
    assert_eq!(provider.request_count(), 2);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
