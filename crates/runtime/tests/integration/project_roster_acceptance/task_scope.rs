use super::*;

#[tokio::test]
async fn creating_a_task_requires_a_project_member_and_keeps_existing_work() {
    let root = TempDir::new().unwrap();
    let store = Store::open(root.path().join("store.sqlite")).unwrap();
    let runtime = Runtime::new(store, root.path().join("artifacts"), vec![], vec![]).unwrap();
    let (project, seat, task) = (ProjectId::new(), SeatId::new(), TaskId::new());
    runtime
        .create_project(
            CommandId::new(),
            project,
            "Project".into(),
            root.path().to_path_buf(),
        )
        .await
        .unwrap();
    runtime
        .create_seat(
            CommandId::new(),
            project,
            seat,
            "Worker".into(),
            "worker".into(),
        )
        .await
        .unwrap();
    runtime
        .create_task(CommandId::new(), project, task, "Existing".into(), seat)
        .await
        .unwrap();
    let before = runtime.project_work_page(project, None, 10).await.unwrap();
    let result = runtime
        .create_task(
            CommandId::new(),
            project,
            TaskId::new(),
            "Invalid".into(),
            SeatId::new(),
        )
        .await;
    assert!(matches!(
        result,
        Err(hull_runtime::RuntimeError::Store(
            hull_store::StoreError::SeatNotFound
        ))
    ));
    assert_eq!(
        runtime.project_work_page(project, None, 10).await.unwrap(),
        before
    );
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn creating_a_task_reports_a_missing_project_before_missing_membership() {
    let root = TempDir::new().unwrap();
    let store = Store::open(root.path().join("store.sqlite")).unwrap();
    let runtime = Runtime::new(store, root.path().join("artifacts"), vec![], vec![]).unwrap();
    let result = runtime
        .create_task(
            CommandId::new(),
            ProjectId::new(),
            TaskId::new(),
            "Invalid".into(),
            SeatId::new(),
        )
        .await;
    assert!(matches!(
        result,
        Err(hull_runtime::RuntimeError::Store(
            hull_store::StoreError::ProjectNotFound
        ))
    ));
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
