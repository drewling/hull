use super::{ensure_test_seat, test_mark_wake_delivered};
use hull_core::{
    AttemptId, CommandId, ContentHash, EffectId, EventCursor, HostRunContext,
    ProjectId, ProjectRelativePath, QueueItemCloseReason, QueueItemId, RunContext, RunId, Scope,
    SeatId, SourceRevision, TaskId, ToolActivityCategory, ToolCallId,
    ToolCallNoDispatchOutcome,
};
use hull_store::{RecordToolCallNotDispatchedInput, Store, StoreError};
use tempfile::TempDir;

#[path = "transactions/host_run.rs"]
mod host_run;
#[path = "transactions/queue_handoffs.rs"]
mod queue_handoffs;
#[path = "transactions/queue_items.rs"]
mod queue_items;
#[path = "transactions/run_cancellation.rs"]
mod run_cancellation;
#[path = "transactions/run_effects.rs"]
mod run_effects;
#[path = "transactions/run_records.rs"]
mod run_records;

fn open_store(directory: &TempDir) -> Store {
    Store::open(directory.path().join("hull.sqlite3")).expect("store should open")
}

fn create_project(store: &Store) -> ProjectId {
    let project = ProjectId::new();
    store
        .create_project(CommandId::new(), project, "Transaction project")
        .expect("project should be created");
    project
}

fn create_run(
    store: &Store,
    project: ProjectId,
    owner: SeatId,
) -> (TaskId, SeatId, RunContext) {
    let task = TaskId::new();
    super::ensure_test_seat(store, project, owner).unwrap();
    store
        .create_task(
            CommandId::new(),
            project,
            task,
            "Recovery task",
            QueueItemId::new(),
            owner,
        )
        .unwrap();
    let context = RunContext::new(
        RunId::new(),
        task,
        Scope::new(project, None, None).unwrap(),
        owner,
        vec![SourceRevision::new(
            ProjectRelativePath::new("instructions.md").unwrap(),
            ContentHash::sha256(b"pinned instructions"),
        )],
    );
    (task, owner, context)
}
