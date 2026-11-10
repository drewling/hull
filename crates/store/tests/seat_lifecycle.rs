use hull_core::{CommandId, ProjectId, QueueItemId, SeatId, TaskId, Timestamp};
use hull_store::{Store, StoreError, WakeFailure};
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

#[test]
fn deferred_wake_survives_reopen_and_rejects_stale_revision() {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("hull.sqlite3");
    let project = ProjectId::new();
    let from = SeatId::new();
    let to = SeatId::new();
    let due_at = Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(10));
    let wake = {
        let store = Store::open(&database).unwrap();
        store
            .create_project(
                CommandId::new(),
                project,
                "Project",
                std::path::Path::new("/project"),
            )
            .unwrap();
        let (task, source) = task_with_owner(&store, project, from);
        store
            .handoff(
                CommandId::new(),
                task,
                source,
                QueueItemId::new(),
                from,
                to,
                from,
            )
            .unwrap();
        let wake = store.pending_wakes(project).unwrap()[0].id;
        store
            .defer_wake(project, wake, to, 0, due_at, WakeFailure::Transient)
            .unwrap();
        wake
    };
    let store = Store::open(database).unwrap();
    let pending = store.pending_wakes(project).unwrap();
    assert_eq!(
        (pending[0].id, pending[0].attempts, pending[0].revision),
        (wake, 1, 1)
    );
    assert_eq!(pending[0].next_attempt_at, Some(due_at));
    assert_eq!(pending[0].last_failure, Some(WakeFailure::Transient));
    assert!(matches!(
        store.defer_wake(project, wake, to, 0, due_at, WakeFailure::Transient),
        Err(StoreError::RevisionConflict)
    ));
}
