use super::open_store;
use hull_core::{
    CommandId, ContentHash, EventCursor, HostRunContext, ProjectId, ProjectRelativePath,
    QueueItemId, RunContext, RunId, Scope, SeatId, SourceRevision, TaskId,
};
use hull_store::{Store, StoreError};
use tempfile::TempDir;

mod host_run;
mod queue_handoffs;
mod run_cancellation;
mod run_effects;
mod run_records;

fn create_project(store: &Store) -> ProjectId {
    let project = ProjectId::new();
    store
        .create_project(
            CommandId::new(),
            project,
            "Transaction project",
            std::path::Path::new("/project"),
        )
        .expect("project should be created");
    project
}

fn create_run(store: &Store, project: ProjectId, owner: SeatId) -> (TaskId, SeatId, RunContext) {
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
