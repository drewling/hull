use hull_core::{
    CommandId, ContentHash, ProjectId, ProjectRelativePath, QueueItemId, RunContext, RunId, Scope,
    SeatId, SourceRevision, TaskId, Timestamp,
};
use hull_store::{SeatLifecycleState, Store, StoreError, WakeFailure};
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
        super::test_set_seat_lifecycle(
            &store,
            CommandId::new(),
            project,
            seat,
            1,
            SeatLifecycleState::IdlePending,
            Timestamp::now(),
            SourceRevision::new(
                ProjectRelativePath::new("settings.json").unwrap(),
                ContentHash::sha256(b"settings-v1"),
            ),
        )
        .unwrap();
        let snapshot = store.startup_snapshot(project, 100).unwrap();
        assert_eq!(snapshot.project, project);
        assert_eq!(snapshot.runs.len(), 1);
        assert_eq!(snapshot.attempts.len(), 0);
        assert_eq!(snapshot.obligations.len(), 1);
        assert_eq!(snapshot.seats[0].state, SeatLifecycleState::IdlePending);
        assert!(matches!(
            super::test_set_seat_lifecycle(
                &store,
                CommandId::new(),
                project,
                seat,
                1,
                SeatLifecycleState::Dormant,
                Timestamp::now(),
                SourceRevision::new(
                    ProjectRelativePath::new("settings.json").unwrap(),
                    ContentHash::sha256(b"stale-settings"),
                ),
            ),
            Err(StoreError::RevisionConflict)
        ));
        assert!(matches!(
            store.startup_snapshot(project, 0),
            Err(StoreError::LimitExceeded)
        ));
    }
    let reopened = Store::open(database).unwrap();
    let snapshot = reopened.startup_snapshot(project, 100).unwrap();
    assert_eq!(snapshot.seats.len(), 1);
    assert_eq!(snapshot.seats[0].revision, 2);
    assert_eq!(snapshot.runs.len(), 1);
}
