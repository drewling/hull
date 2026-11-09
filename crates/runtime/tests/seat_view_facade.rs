use hull_core::{
    AttemptId, AttemptRouteSnapshot, CommandId, ContentBlock, ContentHash, DeliveryGuardState,
    EventCursor, Message, MessageId, ProjectId, ProjectRelativePath, QueueItemId, QuiescenceState,
    Role, RunContext, RunId, Scope, SeatId, SourceRevision, TaskId, ViewAvailability,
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
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "Seat view acceptance".into(),
            root: Some(std::env::temp_dir()),
        })
        .await
        .unwrap();
    runtime
        .submit(RuntimeCommand::CreateSeat {
            command_id: CommandId::new(),
            project,
            seat,
            name: "Builder".into(),
            role: "implementer".into(),
        })
        .await
        .unwrap();
}

#[path = "seat_view_facade/control.rs"]
mod control;
#[path = "seat_view_facade/transcript.rs"]
mod transcript;
