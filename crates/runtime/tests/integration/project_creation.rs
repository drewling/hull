use hull_core::{CommandId, EventCursor, ProjectCreationOutcome, ProjectId};
use hull_runtime::{Runtime, ShutdownMode};
use hull_store::Store;
use tempfile::TempDir;

#[tokio::test]
async fn creating_the_same_canonical_root_twice_keeps_one_project() {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("hull.sqlite3");
    let root = directory.path().join("workspace");
    std::fs::create_dir(&root).unwrap();
    let runtime = Runtime::new(
        Store::open(&database).unwrap(),
        directory.path().join("artifacts"),
        vec![],
        vec![],
    )
    .unwrap();
    let existing_project = ProjectId::new();

    assert_eq!(
        runtime
            .create_project(
                CommandId::new(),
                existing_project,
                "Existing project".into(),
                root.clone(),
            )
            .await
            .unwrap(),
        ProjectCreationOutcome::Created(existing_project)
    );
    let before_duplicate = runtime
        .project_list_changes_after(EventCursor::ZERO)
        .await
        .unwrap();
    let duplicate = runtime
        .create_project(
            CommandId::new(),
            ProjectId::new(),
            "Duplicate request".into(),
            root.join("."),
        )
        .await;
    assert_eq!(
        duplicate.unwrap(),
        ProjectCreationOutcome::AlreadyExists(existing_project)
    );

    let projects = runtime.list_projects(0, 10).await.unwrap().projects;
    assert_eq!(projects.len(), 1);
    assert_eq!(projects[0].id, existing_project);
    assert_eq!(projects[0].name, "Existing project");
    let after_duplicate = runtime
        .project_list_changes_after(EventCursor::ZERO)
        .await
        .unwrap();
    assert_eq!(after_duplicate.next_cursor, before_duplicate.next_cursor);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
