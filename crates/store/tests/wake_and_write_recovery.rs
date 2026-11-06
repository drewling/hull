use hull_core::{
    CommandId, ContentHash, OwnerFence, ProjectId, ProjectRelativePath, QueueItemId, RunContext,
    RunId, Scope, SeatId, SourceRevision, TaskId, Timestamp,
};
use hull_store::{
    LifecyclePreconditions, SeatLifecycleState, Store, StoreError, WakeFailure, WakeState,
    WakeStopReason,
};
use tempfile::TempDir;

fn open_store(directory: &TempDir) -> Store {
    Store::open(directory.path().join("hull.sqlite3")).expect("Store opens")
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

#[test]
#[allow(
    clippy::too_many_lines,
    reason = "One integration scenario checks cursor, snapshot, and live-blocker revalidation before dormancy."
)]
fn checked_dormancy_rechecks_snapshot_cursor_and_live_blockers() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let project = create_project(&store);
    let seat = SeatId::new();
    let (task, _) = create_task(&store, project, seat);
    let fence = acquire(&store, project, seat, "checked-lifecycle-test");
    let context = RunContext::new(
        RunId::new(),
        task,
        Scope::new(project, None, None).unwrap(),
        fence,
        vec![source_revision()],
    );
    let run = context.run;
    store.begin_run(CommandId::new(), context).unwrap();
    let snapshot = store.startup_snapshot(project, 100).unwrap();
    let guard = LifecyclePreconditions {
        expected_snapshot_cursor: snapshot.cursor,
        expected_control_revision: 0,
        now: Timestamp::now(),
    };
    assert!(matches!(
        super::test_set_seat_lifecycle_checked(
            &store,
            CommandId::new(),
            project,
            seat,
            1,
            SeatLifecycleState::Dormant,
            Timestamp::now(),
            source_revision(),
            fence,
            guard,
        ),
        Err(StoreError::LifecycleBlocked)
    ));

    store
        .transition_run(CommandId::new(), run, hull_core::RunState::Cancelled, fence)
        .unwrap();
    store
        .close_queue_item(
            CommandId::new(),
            task,
            store.snapshot(project).unwrap().tasks[0].queue_items[0].id,
            seat,
            hull_core::QueueItemCloseReason::Cancelled,
            fence,
        )
        .unwrap();
    assert!(matches!(
        super::test_set_seat_lifecycle_checked(
            &store,
            CommandId::new(),
            project,
            seat,
            1,
            SeatLifecycleState::Dormant,
            Timestamp::now(),
            source_revision(),
            fence,
            LifecyclePreconditions {
                expected_snapshot_cursor: snapshot.cursor,
                expected_control_revision: 0,
                now: Timestamp::now(),
            },
        ),
        Err(StoreError::RevisionConflict)
    ));
    super::test_set_human_control_lease(
        &store,
        CommandId::new(),
        project,
        seat,
        0,
        Some(hull_store::HumanControlLease {
            project,
            seat,
            generation: fence.generation,
            control_revision: 1,
            expires_at: Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(2)),
        }),
    )
    .unwrap();
    let control_snapshot = store.startup_snapshot(project, 100).unwrap();
    assert!(matches!(
        super::test_set_seat_lifecycle_checked(
            &store,
            CommandId::new(),
            project,
            seat,
            1,
            SeatLifecycleState::Dormant,
            Timestamp::now(),
            source_revision(),
            fence,
            LifecyclePreconditions {
                expected_snapshot_cursor: control_snapshot.cursor,
                expected_control_revision: 0,
                now: Timestamp::now(),
            },
        ),
        Err(StoreError::RevisionConflict)
    ));
    assert!(matches!(
        super::test_set_seat_lifecycle_checked(
            &store,
            CommandId::new(),
            project,
            seat,
            1,
            SeatLifecycleState::Dormant,
            Timestamp::now(),
            source_revision(),
            fence,
            LifecyclePreconditions {
                expected_snapshot_cursor: control_snapshot.cursor,
                expected_control_revision: 1,
                now: Timestamp::now(),
            },
        ),
        Err(StoreError::LifecycleBlocked)
    ));
    let revoke = CommandId::new();
    super::test_set_human_control_lease(&store, revoke, project, seat, 1, None).unwrap();
    let current = store.startup_snapshot(project, 100).unwrap();
    let receipt = super::test_set_seat_lifecycle_checked(
        &store,
        CommandId::new(),
        project,
        seat,
        1,
        SeatLifecycleState::Dormant,
        Timestamp::now(),
        source_revision(),
        fence,
        LifecyclePreconditions {
            expected_snapshot_cursor: current.cursor,
            expected_control_revision: 2,
            now: Timestamp::now(),
        },
    )
    .unwrap();
    assert_eq!(receipt.last_cursor.unwrap().get(), current.cursor.get() + 1);
    assert_eq!(
        store.startup_snapshot(project, 100).unwrap().seats[0].state,
        SeatLifecycleState::Dormant
    );
}

#[test]
#[allow(
    clippy::too_many_lines,
    reason = "One timing-controlled scenario proves only due retry wakes block dormancy."
)]
fn only_due_retry_wakes_block_dormancy() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let project = create_project(&store);
    let source_seat = SeatId::new();
    let target_seat = SeatId::new();
    let (task, source_item) = create_task(&store, project, source_seat);
    let source_fence = acquire(&store, project, source_seat, "wake-source");
    store
        .handoff(
            CommandId::new(),
            task,
            source_item,
            QueueItemId::new(),
            source_seat,
            target_seat,
            source_fence,
        )
        .unwrap();
    let target_item = store
        .snapshot(project)
        .unwrap()
        .tasks
        .into_iter()
        .flat_map(|task| task.queue_items)
        .find(|item| item.owner == target_seat && item.state == "pending")
        .unwrap()
        .id;
    let target_fence = acquire(&store, project, target_seat, "wake-target");
    let wake = store.pending_wakes(project).unwrap()[0].id;
    super::test_defer_wake(
        &store,
        CommandId::new(),
        project,
        wake,
        0,
        Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::hours(1)),
        WakeFailure::Transient,
    )
    .unwrap();
    store
        .close_queue_item(
            CommandId::new(),
            task,
            target_item,
            target_seat,
            hull_core::QueueItemCloseReason::Cancelled,
            target_fence,
        )
        .unwrap();
    let snapshot = store.startup_snapshot(project, 100).unwrap();
    super::test_set_seat_lifecycle_checked(
        &store,
        CommandId::new(),
        project,
        target_seat,
        1,
        SeatLifecycleState::Dormant,
        Timestamp::now(),
        source_revision(),
        target_fence,
        LifecyclePreconditions {
            expected_snapshot_cursor: snapshot.cursor,
            expected_control_revision: 0,
            now: Timestamp::now(),
        },
    )
    .expect("a future retry must not block dormancy");

    let snapshot = store.startup_snapshot(project, 100).unwrap();
    super::test_set_seat_lifecycle_checked(
        &store,
        CommandId::new(),
        project,
        target_seat,
        2,
        SeatLifecycleState::Awake,
        Timestamp::now(),
        source_revision(),
        target_fence,
        LifecyclePreconditions {
            expected_snapshot_cursor: snapshot.cursor,
            expected_control_revision: 0,
            now: Timestamp::now(),
        },
    )
    .unwrap();
    super::test_defer_wake(
        &store,
        CommandId::new(),
        project,
        wake,
        1,
        Timestamp::from_utc(chrono::Utc::now() - chrono::Duration::minutes(1)),
        WakeFailure::Transient,
    )
    .unwrap();
    let snapshot = store.startup_snapshot(project, 100).unwrap();
    assert!(matches!(
        super::test_set_seat_lifecycle_checked(
            &store,
            CommandId::new(),
            project,
            target_seat,
            3,
            SeatLifecycleState::Dormant,
            Timestamp::now(),
            source_revision(),
            target_fence,
            LifecyclePreconditions {
                expected_snapshot_cursor: snapshot.cursor,
                expected_control_revision: 0,
                now: Timestamp::now(),
            },
        ),
        Err(StoreError::LifecycleBlocked)
    ));
}
