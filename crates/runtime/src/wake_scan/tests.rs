use super::*;
use crate::testing::{ScriptedProvider, answered_host_wake, scripted_question};
use crate::{ProviderId, ProviderRegistration, Route, RouteId};
use hull_store::StoreError;
use std::sync::Arc;

async fn open_host(root: &std::path::Path, provider: Arc<ScriptedProvider>) -> Runtime {
    let provider_id = ProviderId::from("host-wake-test");
    Runtime::open_with_providers(
        root,
        vec![Route::new(
            RouteId::from("host-wake-test"),
            provider_id.clone(),
            "https://example.invalid",
            "fixture",
            None,
        )],
        vec![ProviderRegistration {
            id: provider_id,
            name: "Scripted".into(),
            adapter: provider,
        }],
    )
    .await
    .unwrap()
}

#[tokio::test]
async fn direct_host_wake_state_skips_deferral_but_wrapped_state_retries() {
    let root = tempfile::tempdir().unwrap();
    let runtime = open_host(
        root.path(),
        Arc::new(ScriptedProvider::new(vec![scripted_question()])),
    )
    .await;
    let wake = answered_host_wake(&runtime).await.unwrap();
    defer_host_dispatch_error(
        &runtime,
        &wake,
        &RuntimeError::from_store(StoreError::Run(hull_store::RunErrorKind::WakeNotEligible)),
    )
    .await;
    let pending = runtime
        .pending_host_wakes_due_page(Timestamp::now(), None, 10)
        .await
        .unwrap();
    assert_eq!(pending.wakes[0].attempts, 0);

    let wrapped = RuntimeError::from_store(StoreError::caused(
        StoreError::Run(hull_store::RunErrorKind::WakeNotEligible),
        std::io::Error::other("wrapped wake error"),
    ));
    defer_host_dispatch_error(&runtime, &wake, &wrapped).await;
    let later = Timestamp::from_utc(jiff::Timestamp::MAX).unwrap();
    let deferred = runtime
        .pending_host_wakes_due_page(later, None, 10)
        .await
        .unwrap();
    assert_eq!(deferred.wakes[0].attempts, 1);
    runtime.shutdown(crate::ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn direct_dispatch_blocker_skips_deferral_but_wrapped_blocker_retries() {
    let root = tempfile::tempdir().unwrap();
    let runtime = open_host(
        root.path(),
        Arc::new(ScriptedProvider::new(vec![scripted_question()])),
    )
    .await;
    let wake = answered_host_wake(&runtime).await.unwrap();
    let project = ProjectId::new();
    handle_dispatch_error(
        &runtime,
        project,
        &wake,
        &RuntimeError::from_store(StoreError::Work(hull_store::WorkErrorKind::Blocked)),
    )
    .await;
    let pending = runtime
        .pending_host_wakes_due_page(Timestamp::now(), None, 10)
        .await
        .unwrap();
    assert_eq!(pending.wakes[0].attempts, 0);

    let wrapped = RuntimeError::from_store(StoreError::caused(
        StoreError::Work(hull_store::WorkErrorKind::Blocked),
        std::io::Error::other("wrapped blocked work"),
    ));
    handle_dispatch_error(&runtime, project, &wake, &wrapped).await;
    let later = Timestamp::from_utc(jiff::Timestamp::MAX).unwrap();
    let deferred = runtime
        .pending_host_wakes_due_page(later, None, 10)
        .await
        .unwrap();
    assert_eq!(deferred.wakes[0].attempts, 1);
    runtime.shutdown(crate::ShutdownMode::Drain).await.unwrap();
}
