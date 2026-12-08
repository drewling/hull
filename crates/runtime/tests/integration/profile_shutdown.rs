use std::{sync::Arc, time::Duration};

use hull_providers::{ProviderId, Route, RouteId};
use hull_runtime::{
    HostProviderRouteSettings, ProviderRegistration, Runtime, ShutdownMode,
    testing::{ScriptedProvider, text_turn},
};
use hull_store::Store;
use tokio::sync::Notify;

#[tokio::test]
async fn shutdown_cancels_and_joins_a_pending_forget_rebuild() {
    let root = tempfile::tempdir().unwrap();
    let database = root.path().join("hull.sqlite");
    let store = Store::open(&database).unwrap();
    let (project, seat, first) =
        super::profile_cadence::seed_profile(&store, root.path(), "Original");
    let revision = store.user_profile().unwrap().revision;
    let answer = super::profile_cadence::create_question(&store, project, seat);
    let later_answer = super::profile_cadence::create_question(&store, project, seat);
    drop(store);
    let started = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let dropped = Arc::new(Notify::new());
    let provider = Arc::new(
        ScriptedProvider::new(vec![text_turn("Rewritten")])
            .with_gate(started.clone(), release)
            .with_gate_drop_observation(dropped.clone()),
    );
    let provider_id = ProviderId::from("shutdown-profile-provider");
    let route = RouteId::from("shutdown-profile-route");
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
            adapter: provider,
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
    runtime.answer_decision(answer).await.unwrap();
    let profile = runtime.user_profile().await.unwrap();
    assert!(profile.revision > revision);
    runtime
        .forget_profile_evidence(profile.revision, first)
        .await
        .unwrap();
    runtime.answer_decision(later_answer).await.unwrap();
    let pending = runtime.user_profile().await.unwrap();
    assert!(pending.forget_rebuild_required);
    assert_eq!(pending.new_evidence_count, 1);
    runtime.start_routine_scheduler(None).unwrap();
    tokio::time::timeout(Duration::from_secs(5), started.notified())
        .await
        .unwrap();
    tokio::time::timeout(
        Duration::from_secs(5),
        runtime.shutdown(ShutdownMode::CancelActive),
    )
    .await
    .unwrap()
    .unwrap();
    tokio::time::timeout(Duration::from_secs(5), dropped.notified())
        .await
        .unwrap();
    drop(runtime);
    let profile = Store::open(&database).unwrap().user_profile().unwrap();
    assert!(profile.text.is_empty());
    assert!(profile.rewrite_required);
    assert!(profile.forget_rebuild_required);
}
