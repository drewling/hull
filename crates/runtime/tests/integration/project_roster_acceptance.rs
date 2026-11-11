use hull_core::{CommandId, ProjectId, SeatId};
use hull_runtime::{Runtime, ShutdownMode};
use hull_store::Store;
use tempfile::TempDir;

#[tokio::test]
async fn public_runtime_creates_and_reads_project_roster_across_reopen() {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("hull.sqlite3");
    let project = ProjectId::new();
    let seat = SeatId::new();
    let create_project = CommandId::new();
    let create_seat = CommandId::new();

    let runtime = Runtime::new(
        Store::open(&database).unwrap(),
        directory.path().join("artifacts"),
        vec![],
        vec![],
    )
    .unwrap();
    runtime
        .create_project(
            create_project,
            project,
            "Runtime project".into(),
            std::env::temp_dir(),
        )
        .await
        .unwrap();
    runtime
        .create_seat(
            create_seat,
            project,
            seat,
            "Runtime seat".into(),
            "implementer".into(),
        )
        .await
        .unwrap();
    let before_restart = runtime.project_roster(project, 10).await.unwrap();
    assert_eq!(before_restart.project.name, "Runtime project");
    assert_eq!(before_restart.seats.len(), 1);
    assert_eq!(before_restart.seats[0].id, seat);
    assert_eq!(before_restart.seats[0].role, "implementer");
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    drop(runtime);

    let reopened = Runtime::new(
        Store::open(&database).unwrap(),
        directory.path().join("artifacts"),
        vec![],
        vec![],
    )
    .unwrap();
    assert_eq!(
        reopened.project_roster(project, 10).await.unwrap(),
        before_restart
    );
    reopened.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn public_runtime_rejects_invalid_project_roots_without_committing() {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("hull.sqlite3");
    let file_root = directory.path().join("not-a-directory");
    std::fs::write(&file_root, "file").unwrap();
    let runtime = Runtime::new(
        Store::open(&database).unwrap(),
        directory.path().join("artifacts"),
        vec![],
        vec![],
    )
    .unwrap();

    for root in [directory.path().join("missing"), file_root] {
        assert!(matches!(
            runtime
                .create_project(
                    CommandId::new(),
                    ProjectId::new(),
                    "Invalid root".into(),
                    root
                )
                .await,
            Err(hull_runtime::RuntimeError::InvalidProjectRoot)
        ));
        assert_eq!(
            runtime.list_projects(0, 10).await.unwrap().projects,
            Vec::new()
        );
    }

    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
