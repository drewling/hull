use super::open_store;
use hull_core::{CommandId, ProjectId, RunId, RunTarget, SeatId, TaskId};
use hull_store::{NewRun, Store, StoreError};
use tempfile::TempDir;

mod host_run;
mod run_cancellation;
mod run_records;

fn create_project(store: &Store, root_parent: &std::path::Path) -> ProjectId {
    let project = ProjectId::new();
    let root = root_parent.join(format!("project-{project}"));
    std::fs::create_dir_all(&root).unwrap();
    store
        .create_project(CommandId::new(), project, "Transaction project", &root)
        .expect("project should be created");
    project
}

fn create_run(store: &Store, project: ProjectId, owner: SeatId) -> (TaskId, SeatId, NewRun) {
    let task = TaskId::new();
    super::ensure_test_seat(store, project, owner).unwrap();
    store
        .create_task(CommandId::new(), project, task, "Recovery task", owner)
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
