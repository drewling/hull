use hull_core::{
    AttemptId, CommandId, ContentBlock, EventCursor, ExecutionState, Message, MessageId, ProjectId,
    QueueItemId, Role, RunId, SeatId, TaskId, ViewAvailability,
};
use hull_runtime::{Runtime, RuntimeCommand, ShutdownMode};
use hull_store::Store;
use tempfile::TempDir;

fn make_runtime(directory: &TempDir, database: &std::path::Path) -> Runtime {
    Runtime::new(
        Store::open(database).unwrap(),
        directory.path().join("artifacts"),
        vec![],
        vec![],
    )
    .unwrap()
}

async fn create_project_and_seat(runtime: &Runtime, project: ProjectId, seat: SeatId) {
    runtime
        .create_project(
            CommandId::new(),
            project,
            "Seat view acceptance".into(),
            std::env::temp_dir(),
        )
        .await
        .unwrap();
    runtime
        .create_seat(
            CommandId::new(),
            project,
            seat,
            "Builder".into(),
            "implementer".into(),
        )
        .await
        .unwrap();
}

mod snapshot;
mod transcript;
