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
