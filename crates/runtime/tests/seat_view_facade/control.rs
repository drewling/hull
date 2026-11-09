use super::*;

#[tokio::test]
#[allow(
    clippy::too_many_lines,
    reason = "This exercises public Runtime control and reopen against SQLite end to end."
)]
async fn runtime_seat_view_and_control_facade_reopen_without_waking() {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("hull.sqlite3");
    let project = ProjectId::new();
    let seat = SeatId::new();

    let runtime = make_runtime(&directory, &database);
    create_project_and_seat(&runtime, project, seat).await;

    let before = runtime.seat_view_snapshot(project, 10).await.unwrap();
    assert_eq!(before.availability, ViewAvailability::Available(()));
    assert_eq!(before.seats.len(), 1);
    assert_eq!(before.cursor, EventCursor::new(2));
    assert_eq!(before.seats[0].seat, seat);
    assert_eq!(
        before.seats[0].delivery.effective_guard,
        DeliveryGuardState::Unknown
    );
    assert_eq!(
        before.seats[0].delivery.quiescence,
        QuiescenceState::Unknown
    );
    assert!(matches!(
        runtime.seat_view_snapshot(project, 0).await,
        Err(hull_runtime::RuntimeError::Store(
            hull_store::StoreError::LimitExceeded
        ))
    ));
    assert!(matches!(
        runtime.seat_view_snapshot(ProjectId::new(), 10).await,
        Err(hull_runtime::RuntimeError::Store(
            hull_store::StoreError::ProjectNotFound
        ))
    ));

    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    drop(runtime);

    let reopened = make_runtime(&directory, &database);
    let reopened_view = reopened.seat_view_snapshot(project, 10).await.unwrap();
    assert_eq!(reopened_view.project, before.project);
    assert_eq!(reopened_view.cursor, before.cursor);
    assert_eq!(reopened_view.seats[0].seat, before.seats[0].seat);
    assert_eq!(
        reopened_view.seats[0].delivery.effective_guard,
        DeliveryGuardState::Unknown
    );
    reopened.shutdown(ShutdownMode::Drain).await.unwrap();
}
