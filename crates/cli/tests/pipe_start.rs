use hull_core::{CommandId, ProjectId};
use hull_cli as cli;
use hull_runtime::{Runtime, RuntimeCommand, ShutdownMode};
use hull_store::Store;
use tempfile::TempDir;

#[tokio::test]
async fn pipe_start_without_a_default_route_does_not_create_a_seat() {
    let directory = TempDir::new().unwrap();
    let project = ProjectId::new();
    let runtime = Runtime::new(
        Store::open(directory.path().join("hull.sqlite")).unwrap(),
        directory.path().join("artifacts"),
        Vec::new(),
        Vec::new(),
    )
    .unwrap();
    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "Fresh project".into(),
            root: std::env::temp_dir(),
        })
        .await
        .unwrap();

    let error = cli::run_pipe_prompt(
        &runtime,
        project,
        directory.path(),
        &directory.path().join("artifacts"),
        "hello",
    )
    .await
    .unwrap_err();

    assert!(
        error
            .to_string()
            .contains("No provider route is configured")
    );
    assert_eq!(
        runtime
            .seat_view_snapshot(project, 500)
            .await
            .unwrap()
            .seats
            .len(),
        0
    );
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
