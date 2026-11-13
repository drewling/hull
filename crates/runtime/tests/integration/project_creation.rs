use hull_core::{CommandId, ProjectCreationOutcome, ProjectId};
use hull_runtime::{Runtime, ShutdownMode};
use hull_store::Store;
use tempfile::TempDir;

#[tokio::test]
async fn ensuring_an_existing_lead_does_not_emit_a_change() {
    let directory = TempDir::new().unwrap();
    let runtime = Runtime::new(
        Store::open(directory.path().join("hull.sqlite3")).unwrap(),
        directory.path().join("artifacts"),
        vec![],
        vec![],
    )
    .unwrap();
    let project = ProjectId::new();
    runtime
        .create_project(
            CommandId::new(),
            project,
            "Project".into(),
            directory.path().to_owned(),
        )
        .await
        .unwrap();
    let mut changes = runtime.subscribe_changes();
    let first = runtime.ensure_default_project_lead(project).await.unwrap();
    assert!(first.receipt.is_some());
    assert!(
        matches!(changes.try_recv(), Ok(hull_runtime::RuntimeChange::Data { project: Some(changed), .. }) if changed == project)
    );
    let existing = runtime.ensure_default_project_lead(project).await.unwrap();
    assert!(existing.receipt.is_none());
    assert!(matches!(
        changes.try_recv(),
        Err(tokio::sync::broadcast::error::TryRecvError::Empty)
    ));
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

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

    let mut changes = runtime.subscribe_changes();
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
    assert!(matches!(
        changes.try_recv(),
        Ok(hull_runtime::RuntimeChange::Data { .. })
    ));
    assert!(matches!(
        changes.try_recv(),
        Err(tokio::sync::broadcast::error::TryRecvError::Empty)
    ));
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
    assert!(matches!(
        changes.try_recv(),
        Err(tokio::sync::broadcast::error::TryRecvError::Empty)
    ));
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
