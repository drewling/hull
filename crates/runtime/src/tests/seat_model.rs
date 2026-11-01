use super::*;

#[tokio::test]
async fn seat_model_change_replay_returns_original_receipt_after_route_disappears() {
    let root = tempfile::tempdir().unwrap();
    let runtime = test_runtime(root.path());
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    create_project_and_task(&runtime, project, seat, task).await;
    let source = SourceRevision::new(
        ProjectRelativePath::new("host/provider-routes.json").unwrap(),
        ContentHash::sha256(b"host route registry v1"),
    );
    runtime
        .set_initial_host_provider_route_settings(HostProviderRouteSettings {
            default_route: Some(RouteId::from("scripted-route")),
            route_source: Some(source.clone()),
            configured_routes: vec![RouteId::from("scripted-route")],
            ..HostProviderRouteSettings::default()
        })
        .unwrap();

    let command = CommandId::new();
    let target = SeatModelTarget::Explicit(SeatModelRoute::new("scripted-route", source).unwrap());
    let original = runtime
        .request_seat_model_change(command, project, seat, 0, target.clone())
        .await
        .unwrap();
    runtime
        .set_initial_host_provider_route_settings(HostProviderRouteSettings::default())
        .unwrap();

    let replay = runtime
        .request_seat_model_change(command, project, seat, 0, target.clone())
        .await
        .unwrap();
    assert_eq!(replay, original);
    assert!(matches!(
        runtime
            .seat_model_selection(project, seat)
            .await
            .unwrap()
            .current_route,
        SeatModelRouteStatus::Unavailable { .. }
    ));

    let conflict = runtime
        .request_seat_model_change(command, project, seat, 0, SeatModelTarget::HostDefault)
        .await;
    assert!(matches!(
        conflict,
        Err(RuntimeError::Store(StoreError::CommandPayloadConflict))
    ));
}






