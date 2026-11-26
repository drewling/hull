use hull_core::{ProjectCreationOutcome, ProjectId};
use hull_runtime::{Runtime, ShutdownMode};
use hull_store::Store;
use tempfile::TempDir;

#[tokio::test]
async fn user_directory_listing_is_immediate_unbounded_and_project_relative() {
    let scratch = TempDir::new().unwrap();
    let root = scratch.path().join("project");
    std::fs::create_dir(&root).unwrap();
    std::fs::create_dir(root.join("folder")).unwrap();
    std::fs::write(root.join("folder/child.txt"), b"child").unwrap();
    for index in 0..501 {
        std::fs::write(root.join(format!("file-{index}")), b"").unwrap();
    }
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(root.join("folder"), root.join("linked")).unwrap();
        std::os::unix::fs::symlink("loop", root.join("loop")).unwrap();
    }
    let runtime = Runtime::open_local(scratch.path()).await.unwrap();
    let project = ProjectId::new();
    runtime
        .create_project(project, "Project".into(), root.clone())
        .await
        .unwrap();
    let entries = runtime
        .list_user_directory(Some(project), ".".into())
        .await
        .unwrap();
    let root = root.canonicalize().unwrap().join(".");
    assert!(entries.contains(&(root.join("folder"), true)));
    assert!(entries.contains(&(root.join("file-500"), false)));
    assert!(!entries.iter().any(|(path, _)| path.ends_with("child.txt")));
    #[cfg(unix)]
    {
        assert!(entries.contains(&(root.join("linked"), true)));
        assert!(entries.contains(&(root.join("loop"), false)));
    }
    let error = runtime
        .list_user_directory(Some(project), "missing".into())
        .await
        .unwrap_err();
    assert!(
        matches!(error, hull_runtime::RuntimeError::UserFileRead(ref source) if source.kind() == std::io::ErrorKind::NotFound)
    );
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn user_confirmed_file_read_resolves_origin_and_reports_real_errors() {
    let scratch = TempDir::new().unwrap();
    let project_root = scratch.path().join("project");
    std::fs::create_dir(&project_root).unwrap();
    let runtime = Runtime::open_local(scratch.path()).await.unwrap();
    let project = ProjectId::new();
    runtime
        .create_project(project, "Project".into(), project_root.clone())
        .await
        .unwrap();
    let bytes = vec![b'x'; 5 * 1024 * 1024 + 1];
    std::fs::write(project_root.join("large.txt"), &bytes).unwrap();
    std::fs::write(scratch.path().join("shared.txt"), b"shared").unwrap();
    let missing_path = runtime
        .resolve_user_file_path(Some(project), "not-yet-created.txt".into())
        .await
        .unwrap();
    assert_eq!(
        missing_path,
        project_root
            .canonicalize()
            .unwrap()
            .join("not-yet-created.txt")
    );
    let resolved = runtime
        .resolve_user_file_path(Some(project), "../shared.txt".into())
        .await
        .unwrap();
    assert_eq!(
        resolved,
        project_root.canonicalize().unwrap().join("../shared.txt")
    );
    assert_eq!(
        runtime
            .read_user_confirmed_file(Some(project), resolved)
            .await
            .unwrap(),
        b"shared"
    );
    assert_eq!(
        runtime
            .read_user_confirmed_file(Some(project), "large.txt".into())
            .await
            .unwrap(),
        bytes
    );
    assert_eq!(
        runtime
            .read_user_confirmed_file(Some(project), "../shared.txt".into())
            .await
            .unwrap(),
        b"shared"
    );
    assert_eq!(
        runtime
            .read_user_confirmed_file(None, scratch.path().join("shared.txt"))
            .await
            .unwrap(),
        b"shared"
    );
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(
            scratch.path().join("shared.txt"),
            project_root.join("link.txt"),
        )
        .unwrap();
        assert_eq!(
            runtime
                .read_user_confirmed_file(Some(project), "link.txt".into())
                .await
                .unwrap(),
            b"shared"
        );
        let fifo = scratch.path().join("pipe");
        assert!(
            std::process::Command::new("/usr/bin/mkfifo")
                .arg(&fifo)
                .status()
                .unwrap()
                .success()
        );
        let error = tokio::time::timeout(
            std::time::Duration::from_secs(2),
            runtime.read_user_confirmed_file(None, fifo),
        )
        .await
        .expect("FIFO read must not block")
        .unwrap_err();
        assert!(
            matches!(error, hull_runtime::RuntimeError::UserFileRead(ref error) if error.kind() == std::io::ErrorKind::InvalidInput)
        );
    }
    let missing = runtime
        .read_user_confirmed_file(Some(project), "missing.txt".into())
        .await
        .unwrap_err();
    assert!(
        matches!(missing, hull_runtime::RuntimeError::UserFileRead(ref error) if error.kind() == std::io::ErrorKind::NotFound)
    );
    let no_origin = runtime
        .read_user_confirmed_file(None, "shared.txt".into())
        .await
        .unwrap_err();
    assert!(
        matches!(no_origin, hull_runtime::RuntimeError::UserFileRead(ref error) if error.kind() == std::io::ErrorKind::InvalidInput)
    );
    let unknown = runtime
        .read_user_confirmed_file(Some(ProjectId::new()), "shared.txt".into())
        .await
        .unwrap_err();
    assert_eq!(
        unknown.store_error_kind(),
        Some(hull_runtime::RuntimeStoreErrorKind::ProjectNotFound)
    );
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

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
        .create_project(project, "Project".into(), directory.path().to_owned())
        .await
        .unwrap();
    let mut changes = runtime.subscribe_changes();
    let first = runtime.ensure_default_project_lead(project).await.unwrap();
    assert!(first.created);
    assert!(
        matches!(changes.try_recv(), Ok(hull_runtime::RuntimeChange::Data { project: Some(changed), .. }) if changed == project)
    );
    let existing = runtime.ensure_default_project_lead(project).await.unwrap();
    assert!(!existing.created);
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
            .create_project(existing_project, "Existing project".into(), root.clone(),)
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
        .create_project(ProjectId::new(), "Duplicate request".into(), root.join("."))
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
