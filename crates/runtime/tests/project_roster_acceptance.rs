use hull_core::{CommandId, ProjectId, SeatId};
use hull_runtime::{Runtime, RuntimeCommand, ShutdownMode};
use hull_store::Store;
use tempfile::TempDir;

#[tokio::test]
async fn public_runtime_creates_and_reads_project_roster_across_reopen_and_replay() {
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
    let project_receipt = runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: create_project,
            project,
            name: "Runtime project".into(),
        })
        .await
        .unwrap();
    let seat_receipt = runtime
        .submit(RuntimeCommand::CreateSeat {
            command_id: create_seat,
            project,
            seat,
            name: "Runtime seat".into(),
            role: "implementer".into(),
        })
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
        reopened
            .submit(RuntimeCommand::CreateProject {
                command_id: create_project,
                project,
                name: "Runtime project".into(),
            })
            .await
            .unwrap(),
        project_receipt
    );
    assert_eq!(
        reopened
            .submit(RuntimeCommand::CreateSeat {
                command_id: create_seat,
                project,
                seat,
                name: "Runtime seat".into(),
                role: "implementer".into(),
            })
            .await
            .unwrap(),
        seat_receipt
    );
    assert_eq!(
        reopened.project_roster(project, 10).await.unwrap(),
        before_restart
    );
    reopened.shutdown(ShutdownMode::Drain).await.unwrap();
}
