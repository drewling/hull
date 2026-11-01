#![allow(dead_code, unused_imports)]
use hull_core::{
    CommandId, ContentHash, OwnerFence, ProjectId, ProjectRelativePath, QueueItemId, RunContext,
    RunId, Scope, SeatId, SourceRevision, TaskId, Timestamp,
};
use hull_store::{
    RecoveryStart, Store, StoreError, WakeFailure,
    WakeState, WakeStopReason,
};
use tempfile::TempDir;

fn open_store(directory: &TempDir) -> Store {
    Store::open(directory.path().join("hull.sqlite3")).expect("Store opens and migrates")
}

fn create_project(store: &Store) -> ProjectId {
    let project = ProjectId::new();
    store
        .create_project(CommandId::new(), project, "Wake recovery project")
        .unwrap();
    project
}

fn create_task(store: &Store, project: ProjectId, owner: SeatId) -> (TaskId, QueueItemId) {
    let task = TaskId::new();
    let queue_item = QueueItemId::new();
    store
        .create_task(
            CommandId::new(),
            project,
            task,
            "follow-up task",
            queue_item,
            owner,
        )
        .unwrap();
    (task, queue_item)
}

fn acquire(store: &Store, project: ProjectId, seat: SeatId, holder: &str) -> OwnerFence {
    super::test_acquire_owner(
        store,
        project,
        seat,
        holder,
        Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(5)),
    )
    .unwrap()
    .fence
}

fn source_revision() -> SourceRevision {
    SourceRevision::new(
        ProjectRelativePath::new("settings.json").unwrap(),
        ContentHash::sha256(b"settings"),
    )
}

fn begin_recovery(store: &Store, project: ProjectId) -> hull_store::RecoveryLease {
    match store.begin_project_recovery(project).unwrap() {
        RecoveryStart::Lease(lease) => lease,
        RecoveryStart::AlreadyReady => panic!("test requires a closed project recovery gate"),
    }
}

fn prepare_staged_write(
    store: &Store,
    root: &std::path::Path,
    project: ProjectId,
    task: TaskId,
    fence: OwnerFence,
    path: &str,
    bytes: &[u8],
) -> (RunId, CommandId, hull_store::ProjectOperationPermit) {
    let run = RunId::new();
    let operation = store.begin_project_operation(project).unwrap();
    store
        .begin_run(
            CommandId::new(),
            RunContext::new(
                run,
                task,
                Scope::new(project, None, None).unwrap(),
                fence,
                vec![source_revision()],
            ),
            &operation.as_ref(),
        )
        .unwrap();
    let command = CommandId::new();
    store
        .prepare_staged_write(
            command,
            root,
            project,
            run,
            ProjectRelativePath::new(path).unwrap(),
            None,
            bytes,
            fence,
            &operation.as_ref(),
        )
        .unwrap();
    (run, command, operation)
}

#[test]
#[allow(
    clippy::too_many_lines,
    reason = "One reopen scenario verifies stopped-wake history and exact command replay."
)]
fn stopped_wake_preserves_history_and_exact_replay_after_reopen() {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("hull.sqlite3");
    let project;
    let wake;
    let stop_command = CommandId::new();
    let receipt;
    {
        let store = Store::open(&database).unwrap();
        project = create_project(&store);
        let source_owner = SeatId::new();
        let target_owner = SeatId::new();
        let (task, source) = create_task(&store, project, source_owner);
        let fence = acquire(&store, project, source_owner, "stop-wake-test");
        store
            .handoff(
                CommandId::new(),
                task,
                source,
                QueueItemId::new(),
                source_owner,
                target_owner,
                fence,
            )
            .unwrap();
        wake = store.pending_wakes(project).unwrap()[0].id;
        super::test_defer_wake(
            &store,
            CommandId::new(),
            project,
            wake,
            0,
            Timestamp::from_utc(chrono::Utc::now() - chrono::Duration::minutes(1)),
            WakeFailure::Transient,
        )
        .unwrap();
        assert_eq!(
            store
                .pending_wakes_due(project, Timestamp::now(), 10)
                .unwrap()
                .len(),
            1,
            "the wake must be due before stop filtering is tested"
        );
        receipt = super::test_stop_wake(
            &store,
            stop_command,
            project,
            wake,
            1,
            WakeStopReason::AttemptsExhausted,
        )
        .unwrap();
        assert_eq!(store.pending_wakes(project).unwrap().len(), 0);
        assert_eq!(
            store
                .pending_wakes_due(project, Timestamp::now(), 10)
                .unwrap()
                .len(),
            0
        );
        assert_eq!(store.startup_snapshot(project, 100).unwrap().wakes.len(), 0);
        assert!(matches!(
            super::test_claim_wake(
                &store,
                CommandId::new(),
                project,
                wake,
                "stopped-wake-claim",
                Timestamp::now(),
                Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(2)),
            ),
            Err(StoreError::WakeNotEligible)
        ));
    }

    let reopened = Store::open(database).unwrap();
    if let RecoveryStart::Lease(recovery) = reopened.begin_project_recovery(project).unwrap() {
        reopened.finish_project_recovery(recovery).unwrap();
    }
    assert_eq!(
        super::test_stop_wake(
            &reopened,
            stop_command,
            project,
            wake,
            1,
            WakeStopReason::AttemptsExhausted,
        )
        .unwrap(),
        receipt
    );
    let history = reopened.wake_history(project, 10).unwrap();
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].id, wake);
    assert_eq!(history[0].state, WakeState::Stopped);
    assert_eq!(history[0].attempts, 1);
    assert_eq!(history[0].revision, 2);
    assert_eq!(
        history[0].stop_reason,
        Some(WakeStopReason::AttemptsExhausted)
    );
    let stale_stop = super::test_stop_wake(
        &reopened,
        CommandId::new(),
        project,
        wake,
        1,
        WakeStopReason::AttemptsExhausted,
    );
    assert!(
        matches!(stale_stop, Err(StoreError::RevisionConflict)),
        "{stale_stop:?}"
    );
}














