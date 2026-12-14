use hull_core::ProjectId;
use hull_runtime::{Runtime, ShutdownMode};
use tempfile::TempDir;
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
        matches!(no_origin, hull_runtime::RuntimeError::UserFileRead(ref error) if error.kind() == std::io::ErrorKind::NotFound)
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
async fn hull_chat_file_links_use_a_project_name_prefix_before_matching_other_projects() {
    let scratch = TempDir::new().unwrap();
    let measure_root = scratch.path().join("project");
    let other_root = scratch.path().join("other");
    std::fs::create_dir(&measure_root).unwrap();
    std::fs::create_dir(&other_root).unwrap();
    std::fs::create_dir(measure_root.join("reports")).unwrap();
    std::fs::create_dir(other_root.join("Measure")).unwrap();
    std::fs::write(measure_root.join("reports/summary.md"), "measure summary").unwrap();
    std::fs::write(other_root.join("summary.md"), "other summary").unwrap();
    std::fs::write(other_root.join("Measure/missing.md"), "wrong project").unwrap();
    let runtime = Runtime::open_local(scratch.path()).await.unwrap();
    let measure = ProjectId::new();
    runtime
        .create_project(measure, "Measure".into(), measure_root.clone())
        .await
        .unwrap();
    runtime
        .create_project(ProjectId::new(), "Other".into(), other_root)
        .await
        .unwrap();

    assert_eq!(
        runtime
            .resolve_user_file_path(None, "Measure/reports/summary.md".into())
            .await
            .unwrap(),
        measure_root
            .canonicalize()
            .unwrap()
            .join("reports/summary.md")
    );
    assert!(
        runtime
            .resolve_user_file_path(None, "Measure/missing.md".into())
            .await
            .is_err()
    );
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn ambiguous_or_missing_project_prefixed_links_do_not_fall_back_to_another_project() {
    let scratch = TempDir::new().unwrap();
    let first_root = scratch.path().join("first");
    let second_root = scratch.path().join("second");
    std::fs::create_dir(&first_root).unwrap();
    std::fs::create_dir(&second_root).unwrap();
    std::fs::write(first_root.join("summary.md"), "first").unwrap();
    std::fs::write(second_root.join("summary.md"), "second").unwrap();
    let runtime = Runtime::open_local(scratch.path()).await.unwrap();
    runtime
        .create_project(ProjectId::new(), "Measure".into(), first_root)
        .await
        .unwrap();
    runtime
        .create_project(ProjectId::new(), "Measure".into(), second_root)
        .await
        .unwrap();

    for path in ["Measure/summary.md", "Measure/missing.md"] {
        assert!(
            runtime
                .resolve_user_file_path(None, path.into())
                .await
                .is_err()
        );
    }
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
