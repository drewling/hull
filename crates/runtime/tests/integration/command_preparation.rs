use hull_core::{CommandId, ProjectId};
use hull_runtime::{Runtime, ShutdownMode, commands::CommandError};
use hull_store::Store;

#[tokio::test]
async fn project_command_preparation_uses_project_precedence_and_keeps_invocation() {
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("project");
    let user_root = root.path().join("user");
    for directory in [&project_root, &user_root] {
        std::fs::create_dir_all(directory.join(".agents/commands")).unwrap();
    }
    std::fs::write(
        project_root.join(".agents/commands/review.md"),
        "Project review: $1",
    )
    .unwrap();
    std::fs::write(
        user_root.join(".agents/commands/review.md"),
        "User review: $1",
    )
    .unwrap();
    let runtime = Runtime::new(
        Store::open(root.path().join("store.sqlite")).unwrap(),
        root.path().join("artifacts"),
        vec![],
        vec![],
    )
    .unwrap();
    let project = ProjectId::new();
    runtime
        .create_project(CommandId::new(), project, "Project".into(), project_root)
        .await
        .unwrap();
    let registry = runtime
        .command_registry(project, Some(&user_root))
        .await
        .unwrap();
    let expanded = registry
        .expand_message("  /review changes")
        .unwrap()
        .unwrap();
    assert_eq!(expanded.original_message, "  /review changes");
    assert!(
        expanded
            .instruction_layer
            .contains("Project review: changes")
    );
    assert!(!expanded.instruction_layer.contains("User review"));
    assert_eq!(registry.expand_message("ordinary text"), Ok(None));
    assert_eq!(
        registry.expand_message("/Users/x/file"),
        Err(CommandError::NotFound)
    );
    assert_eq!(
        registry.expand_message("/compact 'free form"),
        Err(CommandError::InvalidArguments)
    );
    assert_eq!(
        registry.expand_message("/review 'unclosed"),
        Err(CommandError::InvalidArguments)
    );
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
