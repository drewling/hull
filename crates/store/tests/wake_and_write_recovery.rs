use hull_core::{
    CommandId, ContentHash, OwnerFence, ProjectId, ProjectRelativePath, QueueItemId, RunContext,
    RunId, Scope, SeatId, SourceRevision, TaskId, Timestamp,
};
use hull_store::{
    LifecyclePreconditions, RecoveryStart, SeatLifecycleState, Store, StoreError, WakeFailure,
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
    let operation = store.begin_project_operation(project).unwrap();
    store
        .begin_run(CommandId::new(), context, &operation.as_ref())
        .unwrap();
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
        .transition_run(
            CommandId::new(),
            run,
            hull_core::RunState::Cancelled,
            fence,
            &operation.as_ref(),
        )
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
    reason = "One restart scenario checks pending staged-write visibility and owner-takeover reconciliation."
)]
fn startup_lists_pending_staged_writes_and_reconciles_after_owner_takeover() {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("hull.sqlite3");
    let project_root = directory.path().join("project");
    std::fs::create_dir_all(&project_root).unwrap();
    let project;
    let command = CommandId::new();
    let path = ProjectRelativePath::new("notes/result.md").unwrap();
    let old_fence;
    {
        let store = Store::open(&database).unwrap();
        project = create_project(&store);
        let seat = SeatId::new();
        let (task, _) = create_task(&store, project, seat);
        old_fence = acquire(&store, project, seat, "staged-reconcile-old");
        let run = RunId::new();
        let operation = store.begin_project_operation(project).unwrap();
        store
            .begin_run(
                CommandId::new(),
                RunContext::new(
                    run,
                    task,
                    Scope::new(project, None, None).unwrap(),
                    old_fence,
                    vec![source_revision()],
                ),
                &operation.as_ref(),
            )
            .unwrap();
        store
            .prepare_staged_write(
                command,
                &project_root,
                project,
                run,
                path.clone(),
                None,
                b"recovered bytes",
                old_fence,
                &operation.as_ref(),
            )
            .unwrap();
        let snapshot = store.startup_snapshot(project, 100).unwrap();
        assert_eq!(snapshot.staged_writes.len(), 1);
        assert_eq!(snapshot.staged_writes[0].command_id, command);
        assert_eq!(snapshot.staged_writes[0].owner_fence, old_fence);
        assert!(matches!(
            store.startup_snapshot(project, 3),
            Err(StoreError::LimitExceeded)
        ));
    }
    let reopened = Store::open(&database).unwrap();
    let recovery = begin_recovery(&reopened, project);
    let recovery_ref = recovery.as_ref();
    reopened
        .release_owner_during_recovery(project, old_fence, "staged-reconcile-old", &recovery_ref)
        .unwrap();
    let new_fence = reopened
        .acquire_owner_during_recovery(
            project,
            old_fence.seat,
            "staged-reconcile-new",
            Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(5)),
            &recovery_ref,
        )
        .unwrap()
        .fence;
    let records = reopened
        .reconcile_staged_writes_for_project(&project_root, project, 10, &recovery_ref)
        .unwrap();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].command_id, command);
    assert_eq!(records[0].status, hull_core::FileWriteStatus::Installed);
    assert_eq!(
        std::fs::read(project_root.join("notes/result.md")).unwrap(),
        b"recovered bytes"
    );
    let target = project_root.join("notes/result.md");
    std::fs::remove_file(&target).unwrap();
    let stage = project_root
        .join(".hull/staging")
        .join(format!("{command}.stage"));
    std::fs::write(&stage, b"recovered bytes").unwrap();
    assert_eq!(
        reopened
            .reconcile_staged_writes(&project_root, project, new_fence, &recovery_ref)
            .unwrap(),
        records,
        "reconciliation should replay the original settled record"
    );
    assert!(
        !target.exists(),
        "reconciliation must not reinstall a settled file"
    );
    assert_eq!(
        reopened
            .startup_snapshot(project, 100)
            .unwrap()
            .staged_writes
            .len(),
        0
    );
    assert_eq!(
        reopened
            .reconcile_staged_writes_for_project(&project_root, project, 10, &recovery_ref)
            .unwrap()
            .len(),
        0
    );
    drop(recovery_ref);
    drop(recovery);
    drop(reopened);
    let reopened_again = Store::open(&database).unwrap();
    let recovery_again = begin_recovery(&reopened_again, project);
    let recovery_again_ref = recovery_again.as_ref();
    std::fs::write(&stage, b"recovered bytes").unwrap();
    assert_eq!(
        reopened_again
            .reconcile_staged_writes_for_project(&project_root, project, 10, &recovery_again_ref)
            .unwrap()
            .len(),
        0,
        "startup reconciliation should ignore already settled intents"
    );
    assert_eq!(
        reopened_again
            .reconcile_staged_writes(&project_root, project, new_fence, &recovery_again_ref)
            .unwrap(),
        records
    );
    assert!(
        !target.exists(),
        "reopened reconciliation must not reinstall a settled file"
    );
    let settlements = reopened_again
        .events_after(project, hull_core::EventCursor::ZERO, 100)
        .unwrap()
        .events
        .into_iter()
        .filter(|event| {
            matches!(
                event.event,
                hull_core::DomainEvent::FileWriteSettled { command: id, .. } if id == command
            )
        })
        .count();
    assert_eq!(settlements, 1);
}

#[test]
fn project_human_control_lease_blocks_reconciliation_without_installing_or_settling() {
    let directory = TempDir::new().unwrap();
    let root = directory.path().join("project");
    std::fs::create_dir_all(&root).unwrap();
    let store = open_store(&directory);
    let project = create_project(&store);
    let seat = SeatId::new();
    let (task, _) = create_task(&store, project, seat);
    let owner_fence = acquire(&store, project, seat, "reconcile-human-gate");
    let controlled_seat = SeatId::new();
    let control_fence = acquire(&store, project, controlled_seat, "project-human-control");
    super::test_set_human_control_lease(
        &store,
        CommandId::new(),
        project,
        controlled_seat,
        0,
        Some(hull_store::HumanControlLease {
            project,
            seat: controlled_seat,
            generation: control_fence.generation,
            control_revision: 1,
            expires_at: Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(2)),
        }),
    )
    .unwrap();
    let (_, command, operation) = prepare_staged_write(
        &store,
        &root,
        project,
        task,
        owner_fence,
        "draft.txt",
        b"pending content",
    );
    drop(operation);
    let recovery = begin_recovery(&store, project);
    let recovery_ref = recovery.as_ref();

    assert!(matches!(
        store.reconcile_staged_writes_for_project(&root, project, 10, &recovery_ref),
        Err(StoreError::HumanControlActive)
    ));
    assert!(!root.join("draft.txt").exists());
    let pending = store.startup_snapshot(project, 100).unwrap().staged_writes;
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].command_id, command);
}

#[test]
fn staged_write_reconciliation_limit_fails_before_any_write_is_installed() {
    let directory = TempDir::new().unwrap();
    let root = directory.path().join("project");
    std::fs::create_dir_all(&root).unwrap();
    let store = open_store(&directory);
    let project = create_project(&store);
    let seat = SeatId::new();
    let (task, _) = create_task(&store, project, seat);
    let fence = acquire(&store, project, seat, "reconcile-limit");
    let (_, first, first_operation) =
        prepare_staged_write(&store, &root, project, task, fence, "first.txt", b"first");
    let (_, second, second_operation) =
        prepare_staged_write(&store, &root, project, task, fence, "second.txt", b"second");
    drop(first_operation);
    drop(second_operation);
    let recovery = begin_recovery(&store, project);
    let recovery_ref = recovery.as_ref();

    assert!(matches!(
        store.reconcile_staged_writes_for_project(&root, project, 1, &recovery_ref),
        Err(StoreError::LimitExceeded)
    ));
    assert!(!root.join("first.txt").exists());
    assert!(!root.join("second.txt").exists());
    let pending = store.startup_snapshot(project, 100).unwrap().staged_writes;
    assert_eq!(pending.len(), 2);
    assert!(pending.iter().any(|write| write.command_id == first));
    assert!(pending.iter().any(|write| write.command_id == second));
}

#[test]
fn staged_write_reconciliation_does_not_create_intents() {
    let directory = TempDir::new().unwrap();
    let root = directory.path().join("project");
    std::fs::create_dir_all(&root).unwrap();
    let store = open_store(&directory);
    let project = create_project(&store);
    drop(store.begin_project_operation(project).unwrap());
    let recovery = begin_recovery(&store, project);
    let recovery_ref = recovery.as_ref();

    assert_eq!(
        store
            .reconcile_staged_writes_for_project(&root, project, 10, &recovery_ref)
            .unwrap()
            .len(),
        0
    );
    assert_eq!(
        store
            .startup_snapshot(project, 100)
            .unwrap()
            .staged_writes
            .len(),
        0
    );
    assert!(!root.join(".hull").exists());
}

#[test]
fn pending_staged_write_blocks_dormancy_until_reconciled() {
    let directory = TempDir::new().unwrap();
    let root = directory.path().join("project");
    std::fs::create_dir_all(&root).unwrap();
    let store = open_store(&directory);
    let project = create_project(&store);
    let seat = SeatId::new();
    let (task, queue_item) = create_task(&store, project, seat);
    let fence = acquire(&store, project, seat, "lifecycle-staged-write");
    let (run, _, operation) = prepare_staged_write(
        &store,
        &root,
        project,
        task,
        fence,
        "pending.txt",
        b"pending",
    );
    store
        .transition_run(
            CommandId::new(),
            run,
            hull_core::RunState::Cancelled,
            fence,
            &operation.as_ref(),
        )
        .unwrap();
    store
        .close_queue_item(
            CommandId::new(),
            task,
            queue_item,
            seat,
            hull_core::QueueItemCloseReason::Cancelled,
            fence,
        )
        .unwrap();
    let snapshot = store.startup_snapshot(project, 100).unwrap();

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
        Err(StoreError::LifecycleBlocked)
    ));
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
