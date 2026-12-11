use super::*;

#[tokio::test]
async fn runtime_seat_view_facade_reopens_without_waking() {
    let directory = TempDir::new().unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();

    let runtime = Runtime::open_local(directory.path()).await.unwrap();
    create_project_and_seat(&runtime, project, seat).await;

    let before = runtime.seat_view_snapshot(project, 10).await.unwrap();
    assert_eq!(before.availability, Ok(()));
    // The project's designated lead is provisioned with the project, beside the added seat.
    assert_eq!(before.seats.len(), 2);
    let added = before.seats.iter().find(|view| view.seat == seat).unwrap();
    assert_eq!(added.execution, ExecutionState::Idle);
    assert!(matches!(
        runtime.seat_view_snapshot(project, 0).await,
        Err(hull_runtime::RuntimeError::Store(failure)) if failure.direct_kind() == hull_runtime::RuntimeStoreErrorKind::LimitExceeded
    ));
    assert!(matches!(
        runtime.seat_view_snapshot(ProjectId::new(), 10).await,
        Err(hull_runtime::RuntimeError::Store(failure)) if failure.direct_kind() == hull_runtime::RuntimeStoreErrorKind::ProjectNotFound
    ));

    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    drop(runtime);

    let reopened = Runtime::open_local(directory.path()).await.unwrap();
    let reopened_view = reopened.seat_view_snapshot(project, 10).await.unwrap();
    assert_eq!(reopened_view.project, before.project);
    assert_eq!(reopened_view.seats.len(), before.seats.len());
    assert!(
        reopened_view
            .seats
            .iter()
            .all(|view| view.execution == ExecutionState::Idle)
    );
    reopened.shutdown(ShutdownMode::Drain).await.unwrap();
}
