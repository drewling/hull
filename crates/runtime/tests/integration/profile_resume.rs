use hull_core::{ProjectId, SeatId};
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
    let project = ProjectId::new();
    let seat = SeatId::new();
    let store = Store::open(root.path().join("hull.sqlite")).unwrap();
    store
        .create_project(project, "Profile", &root.path().canonicalize().unwrap())
        .unwrap();
    store
        .create_seat(project, seat, "Requester", "worker")
        .unwrap();
    let answers = (0..8)
        .map(|_| super::profile_cadence::create_question(&store, project, seat))
        .collect::<Vec<_>>();
    drop(store);
    let started = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let provider = Arc::new(
        ScriptedProvider::new(vec![text_turn("Updated")]).with_gate(started.clone(), release),
    );
    let provider_id = ProviderId::from("resume-profile-provider");
    let route = RouteId::from("resume-profile-route");
    let runtime = Runtime::open_with_providers(
        root.path(),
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
    .await
    .unwrap();
    runtime
        .set_initial_host_provider_route_settings(HostProviderRouteSettings {
            default_route: Some(route),
            ..HostProviderRouteSettings::default()
        })
        .unwrap();
    for answer in answers {
        runtime.answer_decision(answer).await.unwrap();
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
