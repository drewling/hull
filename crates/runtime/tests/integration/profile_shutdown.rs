use std::{sync::Arc, time::Duration};

use hull_core::{EventId, Timestamp};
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
    let store = Store::open(root.path().join("store.sqlite")).unwrap();
    let first = EventId::new();
    store
        .edit_user_profile(0, "Original".into(), first, Timestamp::now())
        .unwrap();
    let revision = store.user_profile().unwrap().revision;
    // A decision-created evidence row is added by the shared cadence fixture.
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
            adapter: provider,
        }],
    )
    .unwrap();
    runtime
        .set_initial_host_provider_route_settings(HostProviderRouteSettings {
            default_route: Some(route),
            ..HostProviderRouteSettings::default()
        })
        .unwrap();
    let project = hull_core::ProjectId::new();
    let seat = hull_core::SeatId::new();
    runtime
        .create_project(
            hull_core::CommandId::new(),
            project,
            "Profile".into(),
            root.path().to_path_buf(),
        )
        .await
        .unwrap();
    runtime
        .create_seat(
            hull_core::CommandId::new(),
            project,
            seat,
            "Requester".into(),
            "worker".into(),
        )
        .await
        .unwrap();
    let answer = super::profile_cadence::create_question(&store, project, seat);
    runtime.answer_decision(answer).await.unwrap();
    let profile = store.user_profile().unwrap();
    assert!(profile.revision > revision);
    runtime
        .forget_profile_evidence(profile.revision, first)
        .await
        .unwrap();
    let later_answer = super::profile_cadence::create_question(&store, project, seat);
    runtime.answer_decision(later_answer).await.unwrap();
    let pending = runtime.user_profile().await.unwrap();
    assert!(pending.forget_rebuild_required);
    assert_eq!(pending.new_evidence_count, 1);
    runtime.start_routine_scheduler().unwrap();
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
    let profile = store.user_profile().unwrap();
    assert!(profile.text.is_empty());
    assert!(profile.rewrite_required);
    assert!(profile.forget_rebuild_required);
}
