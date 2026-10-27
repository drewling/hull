use hull_core::{
    AttemptId, AttemptRouteSnapshot, CommandId, ContentHash, EffectId, OwnerFence, ProjectId,
    ProjectRelativePath, QueueItemId, RunContext, RunId, Scope, SeatId, SourceRevision, TaskId,
    Timestamp, ToolCallId,
};
use hull_store::{
    HumanControlLease, SeatLifecycleState, Store, StoreError, WakeFailure, WakeState,
};
use std::sync::{Arc, Barrier};
use tempfile::TempDir;

fn open_store(directory: &TempDir) -> Store {
    Store::open(directory.path().join("lifecycle-race.sqlite3")).expect("Store opens and migrates")
}

fn project_and_owned_task(store: &Store) -> (ProjectId, SeatId, TaskId, QueueItemId, OwnerFence) {
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let item = QueueItemId::new();
    store
        .create_project(CommandId::new(), project, "Lifecycle race project")
        .unwrap();
    store
        .create_task(
            CommandId::new(),
            project,
            task,
            "Lifecycle race task",
            item,
            seat,
        )
        .unwrap();
    let fence = store
        .acquire_owner(
            seat,
            "lifecycle-race",
            Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::hours(1)),
        )
        .unwrap()
        .fence;
    (project, seat, task, item, fence)
}

fn source_revision() -> SourceRevision {
    SourceRevision::new(
        ProjectRelativePath::new("instructions.md").unwrap(),
        ContentHash::sha256(b"Lifecycle race source"),
    )
}

fn begin_run(
    store: &Store,
    project: ProjectId,
    task: TaskId,
    fence: OwnerFence,
) -> (RunId, hull_store::ProjectOperationPermit) {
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
    (run, operation)
}

fn start_attempt(
    store: &Store,
    run: RunId,
    fence: OwnerFence,
    operation: &hull_store::ProjectOperationRef,
) -> AttemptId {
    let attempt = AttemptId::new();
    store
        .start_attempt(
            CommandId::new(),
            run,
            attempt,
            AttemptRouteSnapshot {
                provider: "qa-provider".to_owned(),
                route: "qa-route".to_owned(),
                model: "qa-model".to_owned(),
                source_revision: source_revision(),
                credential_ref: None,
            },
            fence,
            operation,
        )
        .unwrap();
    attempt
}

// Mirrors public lifecycle command fields so each race setup stays explicit.
#[allow(
    clippy::too_many_arguments,
    reason = "The race harness passes each command, seat, fence, and clock value explicitly to vary competing transitions."
)]
fn set_lifecycle(
    store: &Store,
    command: CommandId,
    project: ProjectId,
    seat: SeatId,
    expected_revision: u64,
    state: SeatLifecycleState,
    last_activity_utc: Timestamp,
    fence: OwnerFence,
) -> Result<hull_store::CommitReceipt, StoreError> {
    store.set_seat_lifecycle(
        command,
        project,
        seat,
        expected_revision,
        state,
        last_activity_utc,
        source_revision(),
        fence,
    )
}

#[test]
fn lifecycle_cas_replay_precedes_stale_revision_and_conflict_is_atomic() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let (project, seat, _task, _item, fence) = project_and_owned_task(&store);
    let command = CommandId::new();
    let last_activity = Timestamp::now();

    let first = set_lifecycle(
        &store,
        command,
        project,
        seat,
        0,
        SeatLifecycleState::IdlePending,
        last_activity,
        fence,
    )
    .unwrap();
    assert_eq!(
        set_lifecycle(
            &store,
            command,
            project,
            seat,
            0,
            SeatLifecycleState::IdlePending,
            last_activity,
            fence,
        )
        .unwrap(),
        first,
        "an exact receipt replay must succeed before checking the now-stale revision"
    );

    let cursor_after_commit = store.snapshot(project).unwrap().cursor;
    assert!(matches!(
        set_lifecycle(
            &store,
            CommandId::new(),
            project,
            seat,
            0,
            SeatLifecycleState::Dormant,
            last_activity,
            fence,
        ),
        Err(StoreError::RevisionConflict)
    ));
    assert_eq!(store.snapshot(project).unwrap().cursor, cursor_after_commit);
    let snapshot = store.startup_snapshot(project, 100).unwrap();
    assert_eq!(snapshot.seats.len(), 1);
    assert_eq!(snapshot.seats[0].revision, 1);
    assert_eq!(snapshot.seats[0].state, SeatLifecycleState::IdlePending);
}

#[test]
fn concurrent_lifecycle_writers_with_same_revision_have_one_winner() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let (project, seat, _task, _item, fence) = project_and_owned_task(&store);
    let starting_cursor = store.snapshot(project).unwrap().cursor;
    let barrier = Arc::new(Barrier::new(3));

    let outcomes = std::thread::scope(|scope| {
        let mut workers = Vec::new();
        for state in [SeatLifecycleState::Awake, SeatLifecycleState::IdlePending] {
            let store = store.clone();
            let barrier = barrier.clone();
            workers.push(scope.spawn(move || {
                barrier.wait();
                set_lifecycle(
                    &store,
                    CommandId::new(),
                    project,
                    seat,
                    0,
                    state,
                    Timestamp::now(),
                    fence,
                )
            }));
        }
        barrier.wait();
        workers
            .into_iter()
            .map(|worker| worker.join().unwrap())
            .collect::<Vec<_>>()
    });

    assert_eq!(outcomes.iter().filter(|result| result.is_ok()).count(), 1);
    assert_eq!(
        outcomes
            .iter()
            .filter(|result| matches!(result, Err(StoreError::RevisionConflict)))
            .count(),
        1
    );
    let snapshot = store.startup_snapshot(project, 100).unwrap();
    assert_eq!(snapshot.seats.len(), 1);
    assert_eq!(snapshot.seats[0].revision, 1);
    assert_eq!(
        store
            .events_after(project, starting_cursor, 10)
            .unwrap()
            .events
            .len(),
        1
    );
}

#[test]
fn wake_deferral_replay_precedes_stale_revision_and_conflict_is_atomic() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let project = ProjectId::new();
    store
        .create_project(CommandId::new(), project, "wake revision CAS")
        .unwrap();
    let from = SeatId::new();
    let target = SeatId::new();
    let task = TaskId::new();
    let source = QueueItemId::new();
    store
        .create_task(CommandId::new(), project, task, "wake task", source, from)
        .unwrap();
    let from_fence = store
        .acquire_owner(
            from,
            "lifecycle-race",
            Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::hours(1)),
        )
        .unwrap()
        .fence;
    store
        .handoff(
            CommandId::new(),
            task,
            source,
            QueueItemId::new(),
            from,
            target,
            from_fence,
        )
        .unwrap();
    let wake = store.pending_wakes(project).unwrap()[0].id;
    let retry_at = Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(10));
    let command = CommandId::new();
    let receipt = store
        .defer_wake(command, project, wake, 0, retry_at, WakeFailure::Transient)
        .unwrap();
    assert_eq!(
        store
            .defer_wake(command, project, wake, 0, retry_at, WakeFailure::Transient,)
            .unwrap(),
        receipt,
        "same command and payload replays before checking the stale retry revision"
    );

    let before_conflict = store.pending_wakes(project).unwrap();
    assert!(matches!(
        store.defer_wake(
            CommandId::new(),
            project,
            wake,
            0,
            Timestamp::from_utc(retry_at.as_utc() + chrono::Duration::minutes(1)),
            WakeFailure::Transient,
        ),
        Err(StoreError::RevisionConflict)
    ));
    let after_conflict = store.pending_wakes(project).unwrap();
    assert_eq!(after_conflict, before_conflict);
    assert_eq!(after_conflict[0].revision, 1);
    assert_eq!(after_conflict[0].next_attempt_at, Some(retry_at));
}

#[test]
fn human_lease_revocation_tombstone_survives_reopen_and_blocks_stale_reacquire() {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("lifecycle-race.sqlite3");
    let project = ProjectId::new();
    let seat = SeatId::new();
    let fence;
    let revoked_receipt;
    {
        let store = Store::open(&database).unwrap();
        store
            .create_project(CommandId::new(), project, "lease tombstone")
            .unwrap();
        let task = TaskId::new();
        store
            .create_task(
                CommandId::new(),
                project,
                task,
                "lease task",
                QueueItemId::new(),
                seat,
            )
            .unwrap();
        fence = store
            .acquire_owner(
                seat,
                "lifecycle-race",
                Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::hours(1)),
            )
            .unwrap()
            .fence;
        let lease = HumanControlLease {
            project,
            seat,
            generation: fence.generation,
            control_revision: 1,
            expires_at: Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(20)),
        };
        store
            .set_human_control_lease(CommandId::new(), project, seat, 0, Some(lease))
            .unwrap();
        let revoke_command = CommandId::new();
        revoked_receipt = store
            .set_human_control_lease(revoke_command, project, seat, 1, None)
            .unwrap();
        assert_eq!(
            store
                .set_human_control_lease(revoke_command, project, seat, 1, None)
                .unwrap(),
            revoked_receipt
        );
    }

    let reopened = Store::open(database).unwrap();
    let tombstone = reopened
        .startup_snapshot(project, 100)
        .unwrap()
        .human_control_leases
        .into_iter()
        .find(|record| record.seat == seat)
        .expect("revoked revision remains in startup snapshot");
    assert_eq!(tombstone.control_revision, 2);
    assert!(tombstone.revoked);
    assert_eq!(tombstone.generation, Some(fence.generation));
    assert_eq!(tombstone.expires_at, None);
    assert_eq!(
        reopened
            .human_control_lease(project, seat, Timestamp::now())
            .unwrap(),
        None
    );

    let stale_reacquire = HumanControlLease {
        project,
        seat,
        generation: fence.generation,
        control_revision: 2,
        expires_at: Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(20)),
    };
    assert!(matches!(
        reopened
            .set_human_control_lease(CommandId::new(), project, seat, 1, Some(stale_reacquire),),
        Err(StoreError::RevisionConflict)
    ));
    let unchanged = reopened.startup_snapshot(project, 100).unwrap();
    assert_eq!(unchanged.human_control_leases[0].control_revision, 2);
    assert!(unchanged.human_control_leases[0].revoked);
}

#[test]
fn revoking_a_never_leased_seat_persists_a_revision_tombstone() {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("lifecycle-race-never-leased.sqlite3");
    let project = ProjectId::new();
    let seat = SeatId::new();
    {
        let store = Store::open(&database).unwrap();
        store
            .create_project(CommandId::new(), project, "never-leased tombstone")
            .unwrap();
        store
            .set_human_control_lease(CommandId::new(), project, seat, 0, None)
            .unwrap();
    }

    let reopened = Store::open(database).unwrap();
    let tombstone = reopened
        .startup_snapshot(project, 100)
        .unwrap()
        .human_control_leases
        .into_iter()
        .find(|record| record.seat == seat)
        .expect("revoking an absent row records revision zero's successor");
    assert_eq!(tombstone.control_revision, 1);
    assert!(tombstone.revoked);
    assert_eq!(tombstone.generation, None);
    assert_eq!(tombstone.expires_at, None);
    assert!(matches!(
        reopened.set_human_control_lease(CommandId::new(), project, seat, 0, None),
        Err(StoreError::RevisionConflict)
    ));
}

#[test]
fn claim_wake_uses_injected_retry_and_owner_expiry_time() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let project = ProjectId::new();
    store
        .create_project(CommandId::new(), project, "wake clock")
        .unwrap();
    let from = SeatId::new();
    let target = SeatId::new();
    let task = TaskId::new();
    let source = QueueItemId::new();
    store
        .create_task(CommandId::new(), project, task, "wake task", source, from)
        .unwrap();
    let from_fence = store
        .acquire_owner(
            from,
            "lifecycle-race",
            Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::hours(1)),
        )
        .unwrap()
        .fence;
    store
        .handoff(
            CommandId::new(),
            task,
            source,
            QueueItemId::new(),
            from,
            target,
            from_fence,
        )
        .unwrap();
    let wake = store.pending_wakes(project).unwrap()[0].id;
    let old_target_fence = store
        .acquire_owner(
            target,
            "pre-wake",
            Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(5)),
        )
        .unwrap()
        .fence;
    let due_at = Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(10));
    store
        .defer_wake(
            CommandId::new(),
            project,
            wake,
            0,
            due_at,
            WakeFailure::Transient,
        )
        .unwrap();

    let before_due = Timestamp::from_utc(due_at.as_utc() - chrono::Duration::minutes(1));
    assert_eq!(
        store.pending_wakes_due(project, before_due, 10).unwrap(),
        Vec::new()
    );
    assert!(matches!(
        store.claim_wake(
            CommandId::new(),
            project,
            wake,
            "too-early",
            before_due,
            Timestamp::from_utc(before_due.as_utc() + chrono::Duration::minutes(1)),
        ),
        Err(StoreError::WakeNotEligible)
    ));

    let expires_at = Timestamp::from_utc(due_at.as_utc() + chrono::Duration::minutes(1));
    let claim = store
        .claim_wake(
            CommandId::new(),
            project,
            wake,
            "wake-worker",
            due_at,
            expires_at,
        )
        .expect("wake becomes eligible and prior lease is expired at the supplied time");
    assert_eq!(claim.wake, wake);
    assert!(claim.newly_claimed);
    assert_eq!(claim.lease.fence.seat, target);
    assert_eq!(
        claim.lease.fence.generation.get(),
        old_target_fence.generation.get() + 1
    );
    assert_eq!(
        store.pending_wakes(project).unwrap()[0].state,
        WakeState::Pending
    );
}

#[test]
fn claim_wake_uses_supplied_time_for_human_lease_expiry() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let project = ProjectId::new();
    store
        .create_project(CommandId::new(), project, "human lease clock")
        .unwrap();
    let from = SeatId::new();
    let target = SeatId::new();
    let task = TaskId::new();
    let source = QueueItemId::new();
    store
        .create_task(
            CommandId::new(),
            project,
            task,
            "human gate task",
            source,
            from,
        )
        .unwrap();
    let from_fence = store
        .acquire_owner(
            from,
            "lifecycle-race",
            Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::hours(1)),
        )
        .unwrap()
        .fence;
    store
        .handoff(
            CommandId::new(),
            task,
            source,
            QueueItemId::new(),
            from,
            target,
            from_fence,
        )
        .unwrap();
    let wake = store.pending_wakes(project).unwrap()[0].id;
    let target_fence = store
        .acquire_owner(
            target,
            "pre-wake",
            Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(5)),
        )
        .unwrap()
        .fence;
    let wall_now = Timestamp::now();
    let lease_expiry = Timestamp::from_utc(wall_now.as_utc() + chrono::Duration::minutes(5));
    store
        .set_human_control_lease(
            CommandId::new(),
            project,
            target,
            0,
            Some(HumanControlLease {
                project,
                seat: target,
                generation: target_fence.generation,
                control_revision: 1,
                expires_at: lease_expiry,
            }),
        )
        .unwrap();

    let while_human_controls =
        Timestamp::from_utc(wall_now.as_utc() + chrono::Duration::minutes(1));
    assert!(matches!(
        store.claim_wake(
            CommandId::new(),
            project,
            wake,
            "blocked-worker",
            while_human_controls,
            Timestamp::from_utc(while_human_controls.as_utc() + chrono::Duration::minutes(1)),
        ),
        Err(StoreError::HumanControlActive)
    ));

    let after_human_expiry = Timestamp::from_utc(wall_now.as_utc() + chrono::Duration::minutes(10));
    let claim = store
        .claim_wake(
            CommandId::new(),
            project,
            wake,
            "eligible-worker",
            after_human_expiry,
            Timestamp::from_utc(after_human_expiry.as_utc() + chrono::Duration::minutes(1)),
        )
        .expect("injected time is after the human lease expiry");
    assert_eq!(claim.lease.fence.seat, target);
    assert_eq!(
        claim.lease.fence.generation.get(),
        target_fence.generation.get() + 1
    );
}

#[test]
fn startup_snapshot_rejects_effect_overflow_against_remaining_global_cap() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let (project, _seat, task, _item, fence) = project_and_owned_task(&store);
    let (run, operation) = begin_run(&store, project, task, fence);
    let attempt = start_attempt(&store, run, fence, &operation.as_ref());
    let baseline = store.startup_snapshot(project, 100).unwrap();
    let baseline_records = baseline.runs.len()
        + baseline.attempts.len()
        + baseline.unsettled_effects.len()
        + baseline.obligations.len()
        + baseline.wakes.len()
        + baseline.owners.len()
        + baseline.seats.len()
        + baseline.human_control_leases.len();
    for _ in 0..2 {
        store
            .record_effect_intent(
                CommandId::new(),
                run,
                attempt,
                EffectId::new(),
                ToolCallId::new(),
                "lifecycle-race-effect",
                ContentHash::sha256(b"arguments"),
                fence,
                &operation.as_ref(),
            )
            .unwrap();
    }

    // One new effect fits the remaining global budget, but two must fail the complete
    // snapshot rather than exceeding the caller's cap.
    assert!(matches!(
        store.startup_snapshot(project, baseline_records + 1),
        Err(StoreError::LimitExceeded)
    ));
}

#[test]
fn human_lease_blocks_attempt_and_effect_dispatch_without_mutating_effect_state() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let (project, seat, task, _item, fence) = project_and_owned_task(&store);
    let (run, operation) = begin_run(&store, project, task, fence);
    store
        .set_human_control_lease(
            CommandId::new(),
            project,
            seat,
            0,
            Some(HumanControlLease {
                project,
                seat,
                generation: fence.generation,
                control_revision: 1,
                expires_at: Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(5)),
            }),
        )
        .unwrap();

    let cursor_before_blocked_attempt = store.snapshot(project).unwrap().cursor;
    let blocked_attempt = AttemptId::new();
    assert!(matches!(
        store.start_attempt(
            CommandId::new(),
            run,
            blocked_attempt,
            AttemptRouteSnapshot {
                provider: "qa-provider".to_owned(),
                route: "qa-route".to_owned(),
                model: "qa-model".to_owned(),
                source_revision: source_revision(),
                credential_ref: None,
            },
            fence,
            &operation.as_ref(),
        ),
        Err(StoreError::HumanControlActive)
    ));
    assert_eq!(
        store.startup_snapshot(project, 100).unwrap().attempts.len(),
        0,
        "rejected attempt admission leaves no durable attempt"
    );
    assert_eq!(
        store.snapshot(project).unwrap().cursor,
        cursor_before_blocked_attempt,
        "rejected attempt admission leaves the event stream unchanged"
    );

    store
        .set_human_control_lease(CommandId::new(), project, seat, 1, None)
        .unwrap();
    let attempt = start_attempt(&store, run, fence, &operation.as_ref());
    let effect = EffectId::new();
    store
        .record_effect_intent(
            CommandId::new(),
            run,
            attempt,
            effect,
            ToolCallId::new(),
            "lifecycle-race-effect",
            ContentHash::sha256(b"arguments"),
            fence,
            &operation.as_ref(),
        )
        .unwrap();
    store
        .set_human_control_lease(
            CommandId::new(),
            project,
            seat,
            2,
            Some(HumanControlLease {
                project,
                seat,
                generation: fence.generation,
                control_revision: 3,
                expires_at: Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(5)),
            }),
        )
        .unwrap();

    let cursor_before_dispatch = store.snapshot(project).unwrap().cursor;
    assert!(matches!(
        store.mark_effect_dispatched(CommandId::new(), effect, fence, &operation.as_ref()),
        Err(StoreError::HumanControlActive)
    ));
    let snapshot = store.recovery_snapshot(project).unwrap();
    assert_eq!(snapshot.effects.len(), 1);
    assert_eq!(snapshot.effects[0].state, hull_store::EffectState::Intent);
    assert_eq!(
        store.snapshot(project).unwrap().cursor,
        cursor_before_dispatch,
        "rejected dispatch leaves the event stream unchanged"
    );
}
