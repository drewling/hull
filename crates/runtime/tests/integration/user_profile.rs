use std::sync::Arc;

use hull_providers::{ProviderEvent, RouteId};
use hull_runtime::{
    ProfileUpdate, Runtime, RuntimeError, ShutdownMode,
    testing::{ScriptedProvider, create_question, text_turn, tool_turn},
};
use hull_store::Store;
use tokio_util::sync::CancellationToken;

pub(super) async fn profile_runtime(
    root: &std::path::Path,
    provider: Arc<ScriptedProvider>,
) -> (Runtime, RouteId) {
    let route_id = RouteId::from("profile");
    let (routes, providers) =
        crate::scripted_registry(route_id.clone(), "profile-test", "profile-model", provider);
    let runtime = Runtime::open_with_providers(root, routes, providers)
        .await
        .unwrap();
    (runtime, route_id)
}

/// A written profile with one newer answer it does not yet reflect.
fn seed_stale_profile(root: &std::path::Path, text: &str) {
    let store = Store::open(root.join("hull.sqlite")).unwrap();
    let (project, seat, _) = super::profile_cadence::seed_profile(&store, root, text);
    store
        .answer_decision(create_question(&store, project, seat).unwrap())
        .unwrap();
}

async fn update(runtime: &Runtime, route: &RouteId) -> Result<(), RuntimeError> {
    runtime
        .update_user_profile(
            Some(route.clone()),
            ProfileUpdate::WhenStale,
            CancellationToken::new(),
        )
        .await
}

#[tokio::test]
async fn profile_rewrite_uses_one_tool_free_call_without_a_chat_run() {
    let root = tempfile::tempdir().unwrap();
    seed_stale_profile(root.path(), "Prefer careful releases");
    let provider = Arc::new(ScriptedProvider::new(vec![text_turn(
        "Prefers careful releases.",
    )]));
    let (runtime, route_id) = profile_runtime(root.path(), provider.clone()).await;
    update(&runtime, &route_id).await.unwrap();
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
    seed_stale_profile(root.path(), "Original profile");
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
        update(&runtime, &route).await,
        Err(RuntimeError::ProviderOutputLimitExceeded)
    ));
    // Opening the profile again does not pay for the same failed revision.
    update(&runtime, &route).await.unwrap();
    assert_eq!(provider.request_count(), 1);
    let profile = runtime.user_profile().await.unwrap();
    assert_eq!(profile.text, "Original profile");
    runtime
        .set_profile_learning(profile.revision, true)
        .await
        .unwrap();
    assert!(matches!(
        update(&runtime, &route).await,
        Err(RuntimeError::InvalidUserModelRewriteOutput)
    ));
    assert_eq!(
        runtime.user_profile().await.unwrap().text,
        "Original profile"
    );
    assert_eq!(provider.request_count(), 2);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
