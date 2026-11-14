use super::*;

#[test]
fn admitted_active_work_read_finishes_its_seat_snapshot_during_shutdown() {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .max_blocking_threads(1)
        .build()
        .unwrap()
        .block_on(async {
            let directory = TempDir::new().unwrap();
            let runtime = make_runtime(&directory, &directory.path().join("hull.sqlite3"));
            let project = ProjectId::new();
            create_project_and_seat(&runtime, project, SeatId::new()).await;
            let (started, started_rx) = std::sync::mpsc::channel();
            let (release, release_rx) = std::sync::mpsc::channel();
            let blocker = tokio::task::spawn_blocking(move || {
                started.send(()).unwrap();
                release_rx.recv().unwrap();
            });
            started_rx
                .recv_timeout(std::time::Duration::from_secs(5))
                .unwrap();
            let snapshot = runtime.project_active_work_snapshot(project);
            tokio::pin!(snapshot);
            assert!(futures_util::poll!(snapshot.as_mut()).is_pending());
            let shutdown = runtime.shutdown(ShutdownMode::Drain);
            tokio::pin!(shutdown);
            assert!(futures_util::poll!(shutdown.as_mut()).is_pending());
            assert!(matches!(
                runtime.seat_view_snapshot(project, 10).await,
                Err(hull_runtime::RuntimeError::ShuttingDown)
            ));
            release.send(()).unwrap();
            let result = tokio::time::timeout(std::time::Duration::from_secs(5), snapshot)
                .await
                .unwrap()
                .unwrap();
            assert!(
                result.seat_snapshot.is_ok(),
                "admitted read must finish its seat snapshot"
            );
            blocker.await.unwrap();
            shutdown.await.unwrap();
        });
}

#[tokio::test]
async fn runtime_seat_view_facade_reopens_without_waking() {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("hull.sqlite3");
    let project = ProjectId::new();
    let seat = SeatId::new();

    let runtime = make_runtime(&directory, &database);
    create_project_and_seat(&runtime, project, seat).await;

    let before = runtime.seat_view_snapshot(project, 10).await.unwrap();
    assert_eq!(before.availability, Ok(()));
    assert_eq!(before.seats.len(), 1);
    assert_eq!(before.seats[0].seat, seat);
    assert_eq!(before.seats[0].execution, ExecutionState::Idle);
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
    assert_eq!(reopened_view.seats[0].seat, before.seats[0].seat);
    assert_eq!(reopened_view.seats[0].execution, ExecutionState::Idle);
    reopened.shutdown(ShutdownMode::Drain).await.unwrap();
}
