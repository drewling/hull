use hull_core::ProjectId;
use hull_runtime::{Runtime, ShutdownMode};
use tempfile::TempDir;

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
