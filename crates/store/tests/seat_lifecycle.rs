use hull_core::{
    CommandId, ContentHash, ProjectId, ProjectRelativePath, QueueItemId, RunContext, RunId, Scope,
    SeatId, SourceRevision, TaskId,
};
use hull_store::{Store, StoreError};
use tempfile::TempDir;

fn task_with_owner(store: &Store, project: ProjectId, owner: SeatId) -> (TaskId, QueueItemId) {
    let task = TaskId::new();
    let item = QueueItemId::new();
    store
        .create_task(
            CommandId::new(),
            project,
            task,
            "Seat lifecycle task",
            item,
            owner,
        )
        .unwrap();
    (task, item)
}

fn begin_run(store: &Store, project: ProjectId, task: TaskId, owner: SeatId) {
    let context = RunContext::new(
        RunId::new(),
        task,
        Scope::new(project, None, None).unwrap(),
        owner,
        vec![SourceRevision::new(
            ProjectRelativePath::new("instructions.md").unwrap(),
            ContentHash::sha256(b"source"),
        )],
    );
    store.begin_run(context).unwrap();
}

#[test]
fn startup_snapshot_is_project_scoped_bounded_and_survives_reopen() {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("hull.sqlite3");
    let project = ProjectId::new();
    let seat = SeatId::new();
    {
        let store = Store::open(&database).unwrap();
        store
            .create_project(
                CommandId::new(),
                project,
                "snapshot",
                std::path::Path::new("/project"),
            )
            .unwrap();
        super::ensure_test_seat(&store, project, seat).unwrap();
        let (task, _) = task_with_owner(&store, project, seat);
        begin_run(&store, project, task, seat);
        let snapshot = store.startup_snapshot(project, 100).unwrap();
        assert_eq!(snapshot.project, project);
        assert_eq!(snapshot.runs.len(), 1);
        assert_eq!(snapshot.attempts.len(), 0);
        assert_eq!(snapshot.obligations.len(), 1);
        assert!(matches!(
            store.startup_snapshot(project, 0),
            Err(StoreError::LimitExceeded)
        ));
    }
    let reopened = Store::open(database).unwrap();
    let snapshot = reopened.startup_snapshot(project, 100).unwrap();
    assert_eq!(snapshot.runs.len(), 1);
}
