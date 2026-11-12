use hull_core::{CommandId, ProjectId, SeatId};
use hull_providers::{ProviderId, Route, RouteId};
use hull_runtime::{
    HostProviderRouteSettings, ProviderRegistration, Runtime, ShutdownMode,
    testing::{ScriptedProvider, text_turn},
};
use hull_store::Store;
use std::{sync::Arc, time::Duration};
use tokio::sync::Notify;

#[tokio::test]
async fn paused_threshold_rewrite_starts_when_learning_resumes() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path().join("store.sqlite")).unwrap();
    let started = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let provider = Arc::new(
        ScriptedProvider::new(vec![text_turn("Updated")]).with_gate(started.clone(), release),
    );
    let provider_id = ProviderId::from("resume-profile-provider");
    let route = RouteId::from("resume-profile-route");
    let runtime = Runtime::new(
        store.clone(),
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
    runtime
        .set_initial_host_provider_route_settings(HostProviderRouteSettings {
            default_route: Some(route),
            ..HostProviderRouteSettings::default()
        })
        .unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    runtime
        .create_project(
            CommandId::new(),
            project,
            "Profile".into(),
            root.path().to_path_buf(),
        )
        .await
        .unwrap();
    runtime
        .create_seat(
            CommandId::new(),
            project,
            seat,
            "Requester".into(),
            "worker".into(),
        )
        .await
        .unwrap();
    for _ in 0..8 {
        runtime
            .answer_decision(super::profile_cadence::create_question(
                &store, project, seat,
            ))
            .await
            .unwrap();
    }
    let profile = runtime.user_profile().await.unwrap();
    runtime
        .set_profile_learning(profile.revision, false)
        .await
        .unwrap();
    runtime.start_routine_scheduler().unwrap();
    assert_eq!(provider.request_count(), 0);
    let revision = runtime.user_profile().await.unwrap().revision;
    runtime.set_profile_learning(revision, true).await.unwrap();
    tokio::time::timeout(Duration::from_secs(5), started.notified())
        .await
        .expect("resume should wake the deferred rewrite");
    assert_eq!(provider.request_count(), 1);
    tokio::time::timeout(
        Duration::from_secs(5),
        runtime.shutdown(ShutdownMode::CancelActive),
    )
    .await
    .unwrap()
    .unwrap();
}
