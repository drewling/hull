use super::open_store;
use hull_core::{CommandId, EventCursor, ProjectId, QueueItemId, RunId, RunTarget, SeatId, TaskId};
use hull_store::{NewRun, Store, StoreError};
use tempfile::TempDir;

#[path = "transactions/host_run.rs"]
mod host_run;
#[path = "transactions/run_cancellation.rs"]
mod run_cancellation;
#[path = "transactions/run_records.rs"]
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

fn create_run(store: &Store, project: ProjectId, owner: SeatId) -> (TaskId, SeatId, NewRun) {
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
    let run = NewRun {
        id: RunId::new(),
        target: RunTarget::Project { project, task },
        seat: owner,
        route_id: "route".to_owned(),
        model: "model".to_owned(),
    };
    (task, owner, run)
}
