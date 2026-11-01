#![allow(dead_code, unused_imports)]
use hull_core::{
    Actor, CommandId, ContentHash, ControlHolderId, DeliveryPolicy, EventCursor, ProjectId,
    SeatControlOutcome, SeatControlReason, SeatId, Timestamp,
};
use hull_store::{
    AcquireSeatControlInput, CommitReceipt, HumanControlLease, MAX_PROJECT_LIST_CHANGE_PAGE_SIZE,
    OwnerLease, RecoveryStart, ReleaseSeatControlInput, RequestSeatControlInput, Store, StoreError,
};
use tempfile::TempDir;

fn ensure_test_seat(store: &Store, project: ProjectId, seat: SeatId) -> Result<(), StoreError> {
    let snapshot = store.seat_view_snapshot(project, 500)?;
    if !snapshot.seats.iter().any(|view| view.seat == seat) {
        store.create_seat(CommandId::new(), project, seat, "Test worker", "worker")?;
    }
    Ok(())
}

fn test_acquire_owner(
    store: &Store,
    project: ProjectId,
    seat: SeatId,
    holder: &str,
    expires_at: Timestamp,
) -> Result<OwnerLease, StoreError> {
    ensure_test_seat(store, project, seat)?;
    let permit = store.begin_project_operation(project)?;
    let lease = store.acquire_owner(seat, holder, expires_at, &permit.as_ref())?;
    permit.complete_without_generation(store)?;
    Ok(lease)
}

fn test_release_owner(
    store: &Store,
    project: ProjectId,
    fence: hull_core::OwnerFence,
    holder: &str,
) -> Result<(), StoreError> {
    let permit = store.begin_project_operation(project)?;
    store.release_owner(fence, holder, &permit.as_ref())?;
    permit.complete_without_generation(store)
}

#[allow(clippy::too_many_arguments)]
fn test_set_seat_lifecycle(
    store: &Store,
    command_id: CommandId,
    project: ProjectId,
    seat: SeatId,
    expected_revision: u64,
    state: hull_core::SeatLifecycleState,
    last_activity_utc: Timestamp,
    source_revision: hull_core::SourceRevision,
    fence: hull_core::OwnerFence,
) -> Result<CommitReceipt, StoreError> {
    let operation = store.begin_project_operation(project)?;
    let result = store.set_seat_lifecycle(
        command_id,
        project,
        seat,
        expected_revision,
        state,
        last_activity_utc,
        source_revision,
        fence,
        &operation.as_ref(),
    );
    operation.complete_without_generation(store)?;
    result
}

#[allow(clippy::too_many_arguments)]
fn test_set_seat_lifecycle_checked(
    store: &Store,
    command_id: CommandId,
    project: ProjectId,
    seat: SeatId,
    expected_revision: u64,
    state: hull_core::SeatLifecycleState,
    last_activity_utc: Timestamp,
    source_revision: hull_core::SourceRevision,
    fence: hull_core::OwnerFence,
    preconditions: hull_store::LifecyclePreconditions,
) -> Result<CommitReceipt, StoreError> {
    let operation = store.begin_project_operation(project)?;
    let result = store.set_seat_lifecycle_checked(
        command_id,
        project,
        seat,
        expected_revision,
        state,
        last_activity_utc,
        source_revision,
        fence,
        preconditions,
        &operation.as_ref(),
    );
    operation.complete_without_generation(store)?;
    result
}

fn test_defer_wake(
    store: &Store,
    command_id: CommandId,
    project: ProjectId,
    wake: hull_core::WakeId,
    expected_revision: u64,
    next_attempt_at: Timestamp,
    failure: hull_store::WakeFailure,
) -> Result<CommitReceipt, StoreError> {
    let operation = store.begin_project_operation(project)?;
    let result = store.defer_wake(
        command_id,
        project,
        wake,
        expected_revision,
        next_attempt_at,
        failure,
        &operation.as_ref(),
    );
    operation.complete_without_generation(store)?;
    result
}

fn test_stop_wake(
    store: &Store,
    command_id: CommandId,
    project: ProjectId,
    wake: hull_core::WakeId,
    expected_revision: u64,
    reason: hull_store::WakeStopReason,
) -> Result<CommitReceipt, StoreError> {
    let operation = store.begin_project_operation(project)?;
    let result = store.stop_wake(
        command_id,
        project,
        wake,
        expected_revision,
        reason,
        &operation.as_ref(),
    );
    operation.complete_without_generation(store)?;
    result
}

fn test_mark_wake_delivered(
    store: &Store,
    wake: hull_core::WakeId,
    project: ProjectId,
) -> Result<(), StoreError> {
    let operation = store.begin_project_operation(project)?;
    let result = store.mark_wake_delivered(wake, &operation.as_ref());
    operation.complete_without_generation(store)?;
    result
}

fn test_claim_wake(
    store: &Store,
    command_id: CommandId,
    project: ProjectId,
    wake: hull_core::WakeId,
    holder: &str,
    now: Timestamp,
    expires_at: Timestamp,
) -> Result<hull_store::WakeClaim, StoreError> {
    if let RecoveryStart::Lease(recovery) = store.begin_project_recovery(project)? {
        store.finish_project_recovery(recovery)?;
    }
    let operation = store.begin_project_operation(project)?;
    let result = store.claim_wake(
        command_id,
        project,
        wake,
        holder,
        now,
        expires_at,
        &operation.as_ref(),
    );
    match result {
        Ok(claim) => {
            operation.complete_without_generation(store)?;
            Ok(claim)
        }
        Err(error) => {
            operation.complete_without_generation(store)?;
            Err(error)
        }
    }
}

fn test_set_human_control_lease(
    store: &Store,
    command_id: CommandId,
    project: ProjectId,
    seat: SeatId,
    expected_revision: u64,
    lease: Option<HumanControlLease>,
) -> Result<CommitReceipt, StoreError> {
    if let RecoveryStart::Lease(recovery) = store.begin_project_recovery(project)? {
        store.finish_project_recovery(recovery)?;
    }
    let operation = store.begin_project_operation(project)?;
    let receipt = store.set_human_control_lease(
        command_id,
        project,
        seat,
        expected_revision,
        lease,
        &operation.as_ref(),
    )?;
    operation.complete_without_generation(store)?;
    Ok(receipt)
}

#[test]
fn owner_lease_mutations_reject_a_permit_from_another_project() {
    let directory = TempDir::new().unwrap();
    let store = Store::open(directory.path().join("hull.sqlite3")).unwrap();
    let project_a = ProjectId::new();
    let project_b = ProjectId::new();
    let seat_b = SeatId::new();
    store
        .create_project(CommandId::new(), project_a, "Project A")
        .unwrap();
    store
        .create_project(CommandId::new(), project_b, "Project B")
        .unwrap();
    store
        .create_seat(CommandId::new(), project_b, seat_b, "Seat B", "worker")
        .unwrap();

    let expiry = Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(5));
    let owner_lease = test_acquire_owner(&store, project_b, seat_b, "owner-b", expiry).unwrap();
    let permit_a = store.begin_project_operation(project_a).unwrap();
    let operation_a = permit_a.as_ref();
    assert!(matches!(
        store.acquire_owner(seat_b, "wrong-project", expiry, &operation_a),
        Err(StoreError::InvalidOperationPermit)
    ));
    assert!(matches!(
        store.renew_owner(owner_lease.fence, "owner-b", expiry, &operation_a),
        Err(StoreError::InvalidOperationPermit)
    ));
    assert!(matches!(
        store.release_owner(owner_lease.fence, "owner-b", &operation_a),
        Err(StoreError::InvalidOperationPermit)
    ));

    // A failed scoped mutation leaves the original project permit usable for its owner cleanup.
    permit_a.complete_without_generation(&store).unwrap();
    test_release_owner(&store, project_b, owner_lease.fence, "owner-b").unwrap();
}

#[test]
fn human_control_receipts_cannot_be_replayed_with_another_project_permit() {
    let directory = TempDir::new().unwrap();
    let store = Store::open(directory.path().join("hull.sqlite3")).unwrap();
    let project_a = ProjectId::new();
    let project_b = ProjectId::new();
    let seat_b = SeatId::new();
    store
        .create_project(CommandId::new(), project_a, "Project A")
        .unwrap();
    store
        .create_project(CommandId::new(), project_b, "Project B")
        .unwrap();
    store
        .create_seat(CommandId::new(), project_b, seat_b, "Seat B", "worker")
        .unwrap();

    let owner = test_acquire_owner(
        &store,
        project_b,
        seat_b,
        "owner-b",
        Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(5)),
    )
    .unwrap();
    let command_id = CommandId::new();
    let expiry = Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(5));
    let lease = HumanControlLease {
        project: project_b,
        seat: seat_b,
        generation: owner.fence.generation,
        control_revision: 1,
        expires_at: expiry,
    };
    test_set_human_control_lease(
        &store,
        command_id,
        project_b,
        seat_b,
        0,
        Some(lease.clone()),
    )
    .unwrap();

    let permit_a = store.begin_project_operation(project_a).unwrap();
    assert!(matches!(
        store.set_human_control_lease(
            command_id,
            project_b,
            seat_b,
            0,
            Some(lease),
            &permit_a.as_ref(),
        ),
        Err(StoreError::InvalidOperationPermit)
    ));
    permit_a.complete_without_generation(&store).unwrap();
}

#[test]
fn human_control_revocation_cannot_reopen_automatic_work_during_recovery() {
    let directory = TempDir::new().unwrap();
    let store = Store::open(directory.path().join("human-control-close.sqlite3")).unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    store
        .create_project(CommandId::new(), project, "Human control close")
        .unwrap();
    ensure_test_seat(&store, project, seat).unwrap();
    let owner = test_acquire_owner(
        &store,
        project,
        seat,
        "human-control-owner",
        Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(5)),
    )
    .unwrap();

    let lease = HumanControlLease {
        project,
        seat,
        generation: owner.fence.generation,
        control_revision: 1,
        expires_at: Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(5)),
    };
    let operation = store.begin_project_operation(project).unwrap();
    let operation_ref = operation.as_ref();
    store
        .set_human_control_lease(
            CommandId::new(),
            project,
            seat,
            0,
            Some(lease.clone()),
            &operation_ref,
        )
        .expect("an active operation may add a pause marker");

    drop(operation);
    let RecoveryStart::Lease(recovery) = store.begin_project_recovery(project).unwrap() else {
        panic!("abandoned permit should leave a retryable recovery close");
    };
    let revoke_command = CommandId::new();
    assert!(matches!(
        store.set_human_control_lease(revoke_command, project, seat, 1, None, &operation_ref,),
        Err(StoreError::RecoveryInProgress)
    ));
    assert_eq!(
        store
            .human_control_lease(project, seat, Timestamp::now())
            .unwrap(),
        Some(lease)
    );

    recovery.finish(&store).unwrap();

    let retry = store.begin_project_operation(project).unwrap();
    store
        .set_human_control_lease(revoke_command, project, seat, 1, None, &retry.as_ref())
        .expect("the denied command must not have left a receipt");
    retry.complete_without_generation(&store).unwrap();
    assert!(
        store
            .human_control_lease(project, seat, Timestamp::now())
            .unwrap()
            .is_none()
    );
}

#[test]
fn wake_claim_receipts_cannot_be_replayed_with_another_project_permit() {
    let directory = TempDir::new().unwrap();
    let store = Store::open(directory.path().join("hull.sqlite3")).unwrap();
    let project_a = ProjectId::new();
    let project_b = ProjectId::new();
    let source_seat = SeatId::new();
    let target_seat = SeatId::new();
    store
        .create_project(CommandId::new(), project_a, "Project A")
        .unwrap();
    store
        .create_project(CommandId::new(), project_b, "Project B")
        .unwrap();
    store
        .create_seat(
            CommandId::new(),
            project_b,
            source_seat,
            "Source B",
            "worker",
        )
        .unwrap();
    store
        .create_seat(
            CommandId::new(),
            project_b,
            target_seat,
            "Target B",
            "worker",
        )
        .unwrap();
    let task = hull_core::TaskId::new();
    let source_item = hull_core::QueueItemId::new();
    store
        .create_task(
            CommandId::new(),
            project_b,
            task,
            "Wake replay task",
            source_item,
            source_seat,
        )
        .unwrap();
    let owner = test_acquire_owner(
        &store,
        project_b,
        source_seat,
        "owner-b",
        Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(5)),
    )
    .unwrap();
    store
        .handoff(
            CommandId::new(),
            task,
            source_item,
            hull_core::QueueItemId::new(),
            source_seat,
            target_seat,
            owner.fence,
        )
        .unwrap();
    let wake = store.pending_wakes(project_b).unwrap()[0].id;
    let command_id = CommandId::new();
    let now = Timestamp::now();
    let expires_at = Timestamp::from_utc(now.as_utc() + chrono::Duration::minutes(5));
    test_claim_wake(
        &store, command_id, project_b, wake, "target-b", now, expires_at,
    )
    .unwrap();

    let permit_a = store.begin_project_operation(project_a).unwrap();
    assert!(matches!(
        store.claim_wake(
            command_id,
            project_b,
            wake,
            "target-b",
            now,
            expires_at,
            &permit_a.as_ref(),
        ),
        Err(StoreError::InvalidOperationPermit)
    ));
    permit_a.complete_without_generation(&store).unwrap();
}

fn create_control_seat(store: &Store) -> (ProjectId, SeatId) {
    let project = ProjectId::new();
    let seat = SeatId::new();
    store
        .create_project(CommandId::new(), project, "Control gate test")
        .unwrap();
    store
        .create_seat(CommandId::new(), project, seat, "Control seat", "agent")
        .unwrap();
    (project, seat)
}

fn acquire_control(
    store: &Store,
    project: ProjectId,
    seat: SeatId,
) -> (
    CommandId,
    CommandId,
    ControlHolderId,
    CommandId,
    ContentHash,
) {
    let holder = ControlHolderId::new();
    let runtime_epoch = CommandId::new();
    let request = CommandId::new();
    store
        .request_seat_control(
            request,
            RequestSeatControlInput {
                project,
                seat,
                expected_generation: None,
                expected_control_revision: 0,
                actor: Actor::User,
                holder,
                runtime_epoch,
            },
        )
        .unwrap();
    let lease_hash = ContentHash::sha256(b"control-gate-test-lease");
    let acquire_command = CommandId::new();
    store
        .acquire_seat_control(
            acquire_command,
            AcquireSeatControlInput {
                project,
                seat,
                request,
                expected_generation: None,
                expected_control_revision: 1,
                actor: Actor::User,
                holder,
                runtime_epoch,
                lease_hash: lease_hash.clone(),
                runtime_quiescent: true,
            },
        )
        .unwrap();
    (request, acquire_command, holder, runtime_epoch, lease_hash)
}

#[test]
fn takeover_pause_remains_available_while_project_is_closing() {
    let directory = TempDir::new().unwrap();
    let store = Store::open(directory.path().join("control-pause.sqlite3")).unwrap();
    let (project, seat) = create_control_seat(&store);
    let abandoned = store.begin_project_operation(project).unwrap();
    drop(abandoned);

    let command = CommandId::new();
    let input = RequestSeatControlInput {
        project,
        seat,
        expected_generation: None,
        expected_control_revision: 0,
        actor: Actor::User,
        holder: ControlHolderId::new(),
        runtime_epoch: CommandId::new(),
    };
    let receipt = store.request_seat_control(command, input).unwrap();
    assert_eq!(store.request_seat_control(command, input).unwrap(), receipt);

    let RecoveryStart::Lease(recovery) = store.begin_project_recovery(project).unwrap() else {
        panic!("abandoned admission must leave a retryable recovery close");
    };
    recovery.finish(&store).unwrap();
}

#[test]
fn automatic_delivery_cannot_reopen_during_recovery() {
    let directory = TempDir::new().unwrap();
    let store = Store::open(directory.path().join("control-policy-close.sqlite3")).unwrap();
    let (project, seat) = create_control_seat(&store);
    let abandoned = store.begin_project_operation(project).unwrap();
    drop(abandoned);

    store
        .set_seat_delivery_policy(
            CommandId::new(),
            project,
            seat,
            None,
            0,
            DeliveryPolicy::Paused,
        )
        .expect("pausing delivery remains available while Closing");
    let before = store.events_after(project, EventCursor::ZERO, 100).unwrap();
    assert!(matches!(
        store.set_seat_delivery_policy(
            CommandId::new(),
            project,
            seat,
            None,
            1,
            DeliveryPolicy::Automatic,
        ),
        Err(StoreError::RecoveryBlocked)
    ));
    assert_eq!(
        store.events_after(project, EventCursor::ZERO, 100).unwrap(),
        before,
        "denied automatic handback must not append a policy event"
    );
}

#[test]
fn live_operation_records_blocked_control_without_granting_custody() {
    let directory = TempDir::new().unwrap();
    let store = Store::open(directory.path().join("control-live-block.sqlite3")).unwrap();
    let (project, seat) = create_control_seat(&store);
    let holder = ControlHolderId::new();
    let runtime_epoch = CommandId::new();
    let request = CommandId::new();
    store
        .request_seat_control(
            request,
            RequestSeatControlInput {
                project,
                seat,
                expected_generation: None,
                expected_control_revision: 0,
                actor: Actor::User,
                holder,
                runtime_epoch,
            },
        )
        .unwrap();

    let operation = store.begin_project_operation(project).unwrap();
    let command = CommandId::new();
    let input = AcquireSeatControlInput {
        project,
        seat,
        request,
        expected_generation: None,
        expected_control_revision: 1,
        actor: Actor::User,
        holder,
        runtime_epoch,
        lease_hash: ContentHash::sha256(b"must-not-become-a-control-lease"),
        runtime_quiescent: false,
    };
    let blocked = store
        .acquire_seat_control(command, input.clone())
        .expect("live execution can durably report a blocked takeover");
    assert_eq!(blocked.status.outcome, SeatControlOutcome::Blocked);
    assert_eq!(
        blocked.status.reason,
        Some(SeatControlReason::ExecutionInFlight)
    );
    assert!(
        !blocked.lease_valid,
        "a blocked result must not grant custody"
    );

    let events = store.events_after(project, EventCursor::ZERO, 100).unwrap();
    let replay = store.acquire_seat_control(command, input.clone()).unwrap();
    assert_eq!(replay.status.receipt, blocked.status.receipt);
    assert!(!replay.lease_valid);
    assert_eq!(
        store.events_after(project, EventCursor::ZERO, 100).unwrap(),
        events
    );

    drop(operation);
    let RecoveryStart::Lease(recovery) = store.begin_project_recovery(project).unwrap() else {
        panic!("abandoned operation must leave recovery available");
    };
    let closing_events = store.events_after(project, EventCursor::ZERO, 100).unwrap();
    assert!(matches!(
        store.acquire_seat_control(CommandId::new(), input.clone()),
        Err(StoreError::RecoveryRequired | StoreError::RecoveryInProgress)
    ));
    let closing_replay = store.acquire_seat_control(command, input).unwrap();
    assert_eq!(closing_replay.status.receipt, blocked.status.receipt);
    assert!(!closing_replay.lease_valid);
    assert_eq!(
        store.events_after(project, EventCursor::ZERO, 100).unwrap(),
        closing_events,
        "Closing denial and historical replay must not mutate control state"
    );
    recovery.finish(&store).unwrap();
}

#[test]
fn seat_control_acquisition_serializes_with_project_operation_admission() {
    let directory = TempDir::new().unwrap();
    let store = Store::open(directory.path().join("control-acquire.sqlite3")).unwrap();
    let (project, seat) = create_control_seat(&store);
    let holder = ControlHolderId::new();
    let runtime_epoch = CommandId::new();
    let request = CommandId::new();
    store
        .request_seat_control(
            request,
            RequestSeatControlInput {
                project,
                seat,
                expected_generation: None,
                expected_control_revision: 0,
                actor: Actor::User,
                holder,
                runtime_epoch,
            },
        )
        .unwrap();
    let command = CommandId::new();
    let input = AcquireSeatControlInput {
        project,
        seat,
        request,
        expected_generation: None,
        expected_control_revision: 1,
        actor: Actor::User,
        holder,
        runtime_epoch,
        lease_hash: ContentHash::sha256(b"control-gate-test-lease"),
        runtime_quiescent: true,
    };

    let operation = store.begin_project_operation(project).unwrap();
    assert!(matches!(
        store.acquire_seat_control(command, input.clone()),
        Err(StoreError::RecoveryBlocked)
    ));
    operation.complete_without_generation(&store).unwrap();

    let acquired = store.acquire_seat_control(command, input.clone()).unwrap();
    assert_eq!(acquired.status.outcome, SeatControlOutcome::Acquired);
    assert!(acquired.lease_valid);
    let events_after_acquire = store.events_after(project, EventCursor::ZERO, 100).unwrap();

    let unrelated_operation = store.begin_project_operation(project).unwrap();
    let replay = store.acquire_seat_control(command, input.clone()).unwrap();
    assert_eq!(replay.status.receipt, acquired.status.receipt);
    assert!(!replay.lease_valid);
    assert_eq!(
        store.events_after(project, EventCursor::ZERO, 100).unwrap(),
        events_after_acquire
    );
    unrelated_operation
        .complete_without_generation(&store)
        .unwrap();

    let still_live = store.begin_project_operation(project).unwrap();
    let worker = still_live.fork_worker().unwrap();
    let abandoned = store.begin_project_operation(project).unwrap();
    drop(abandoned);
    let closing_replay = store.acquire_seat_control(command, input.clone()).unwrap();
    assert_eq!(closing_replay.status.receipt, acquired.status.receipt);
    assert!(!closing_replay.lease_valid);
    assert_eq!(
        store.events_after(project, EventCursor::ZERO, 100).unwrap(),
        events_after_acquire
    );
    worker.complete_after_quiescence().unwrap();
    still_live.complete_without_generation(&store).unwrap();

    let RecoveryStart::Lease(recovery) = store.begin_project_recovery(project).unwrap() else {
        panic!("abandoned operation must leave the project closed for recovery");
    };
    recovery.finish(&store).unwrap();
    let recovered_replay = store.acquire_seat_control(command, input).unwrap();
    assert_eq!(recovered_replay.status.receipt, acquired.status.receipt);
    assert!(recovered_replay.lease_valid);
}

#[test]
fn quiescent_takeover_retry_stays_blocked_if_permit_drains_before_status_retry() {
    let directory = TempDir::new().unwrap();
    let store = Store::open(directory.path().join("control-drained-retry.sqlite3")).unwrap();
    let (project, seat) = create_control_seat(&store);
    let holder = ControlHolderId::new();
    let runtime_epoch = CommandId::new();
    let request = CommandId::new();
    store
        .request_seat_control(
            request,
            RequestSeatControlInput {
                project,
                seat,
                expected_generation: None,
                expected_control_revision: 0,
                actor: Actor::User,
                holder,
                runtime_epoch,
            },
        )
        .unwrap();
    let operation = store.begin_project_operation(project).unwrap();
    let command = CommandId::new();
    let quiescent_input = AcquireSeatControlInput {
        project,
        seat,
        request,
        expected_generation: None,
        expected_control_revision: 1,
        actor: Actor::User,
        holder,
        runtime_epoch,
        lease_hash: ContentHash::sha256(b"drained retry cannot issue a lease"),
        runtime_quiescent: true,
    };

    assert!(matches!(
        store.acquire_seat_control(command, quiescent_input.clone()),
        Err(StoreError::RecoveryBlocked)
    ));
    operation.complete_without_generation(&store).unwrap();

    let status_input = AcquireSeatControlInput {
        runtime_quiescent: false,
        ..quiescent_input.clone()
    };
    let blocked = store
        .acquire_seat_control(command, status_input)
        .expect("the status-only retry records conservative Blocked after drain");
    assert_eq!(blocked.status.outcome, SeatControlOutcome::Blocked);
    assert_eq!(
        blocked.status.reason,
        Some(SeatControlReason::ExecutionInFlight)
    );
    assert!(!blocked.lease_valid);

    let events = store.events_after(project, EventCursor::ZERO, 100).unwrap();
    let replay = store
        .acquire_seat_control(command, quiescent_input)
        .expect("the retry receipt replays even when its original quiescent bit differs");
    assert_eq!(replay.status, blocked.status);
    assert!(!replay.lease_valid);
    assert_eq!(
        store.events_after(project, EventCursor::ZERO, 100).unwrap(),
        events
    );
}

#[test]
fn seat_control_handback_needs_a_live_ready_project_permit() {
    let directory = TempDir::new().unwrap();
    let store = Store::open(directory.path().join("control-release.sqlite3")).unwrap();
    let (project, seat) = create_control_seat(&store);
    let (request, acquire_command, holder, runtime_epoch, lease_hash) =
        acquire_control(&store, project, seat);
    let release_command = CommandId::new();
    let input = ReleaseSeatControlInput {
        project,
        seat,
        request,
        expected_generation: None,
        expected_control_revision: 2,
        actor: Actor::User,
        holder,
        runtime_epoch,
        lease_hash: lease_hash.clone(),
    };

    let operation = store.begin_project_operation(project).unwrap();
    let operation_reference = operation.as_ref();
    let abandoned_sibling = store.begin_project_operation(project).unwrap();
    drop(abandoned_sibling);
    assert!(matches!(
        store.release_seat_control(release_command, input.clone(), &operation_reference),
        Err(StoreError::RecoveryRequired)
    ));
    operation.complete_without_generation(&store).unwrap();

    let RecoveryStart::Lease(recovery) = store.begin_project_recovery(project).unwrap() else {
        panic!("closing admission must leave the project available for recovery");
    };
    recovery.finish(&store).unwrap();

    let replayed_acquire = store
        .acquire_seat_control(
            acquire_command,
            AcquireSeatControlInput {
                project,
                seat,
                request,
                expected_generation: None,
                expected_control_revision: 1,
                actor: Actor::User,
                holder,
                runtime_epoch,
                lease_hash,
                runtime_quiescent: true,
            },
        )
        .unwrap();
    assert!(
        replayed_acquire.lease_valid,
        "denied handback did not revoke lease"
    );

    let operation = store.begin_project_operation(project).unwrap();
    let released = store
        .release_seat_control(release_command, input, &operation.as_ref())
        .unwrap();
    assert_eq!(released.outcome, SeatControlOutcome::Released);
    operation.complete_without_generation(&store).unwrap();
}

#[test]
fn project_list_snapshot_and_change_pages_cover_cross_project_updates() {
    let directory = TempDir::new().unwrap();
    let store = Store::open(directory.path().join("hull.sqlite3")).unwrap();
    let first = ProjectId::new();
    let second = ProjectId::new();
    let created_first = store
        .create_project(CommandId::new(), first, "First")
        .unwrap();
    store
        .create_project(CommandId::new(), second, "Second")
        .unwrap();
    let baseline = store.project_list_snapshot(0, 10).unwrap();
    assert_eq!(baseline.page.projects.len(), 2);
    assert!(baseline.cursor >= created_first.last_cursor.unwrap());

    let third = ProjectId::new();
    store
        .create_project(CommandId::new(), third, "Third")
        .unwrap();
    store
        .create_seat(
            CommandId::new(),
            first,
            SeatId::new(),
            "Builder",
            "implementer",
        )
        .unwrap();
    store
        .rename_project(CommandId::new(), second, "Renamed")
        .unwrap();
    store
        .set_project_archived(CommandId::new(), first, true)
        .unwrap();
    store
        .reorder_project(CommandId::new(), second, None)
        .unwrap();

    let first_page = store
        .project_list_changes_after(baseline.cursor, 2)
        .unwrap();
    assert_eq!(first_page.changed_projects, vec![third]);
    assert_eq!(first_page.changed_seat_name_projects, vec![first]);
    assert!(first_page.has_more);
    assert_eq!(
        store
            .project_list_changes_after(baseline.cursor, 2)
            .unwrap(),
        first_page
    );
    let fourth = ProjectId::new();
    store
        .create_project(CommandId::new(), fourth, "Beyond captured horizon")
        .unwrap();
    let second_page = store
        .project_list_changes_through(first_page.next_cursor, first_page.high_water, 2)
        .unwrap();
    assert_eq!(second_page.changed_projects, vec![second, first]);
    assert!(second_page.has_more);
    let final_page = store
        .project_list_changes_through(second_page.next_cursor, first_page.high_water, 2)
        .unwrap();
    assert_eq!(final_page.changed_projects, vec![second]);
    assert!(!final_page.has_more);
    assert_eq!(final_page.next_cursor, first_page.high_water);
    let later_page = store
        .project_list_changes_after(final_page.next_cursor, 2)
        .unwrap();
    assert_eq!(later_page.changed_projects, vec![fourth]);

    let current = store.project_list_snapshot(0, 10).unwrap();
    assert!(current.cursor >= final_page.next_cursor);
    let project_named = |id| {
        current
            .page
            .projects
            .iter()
            .find(|project| project.id == id)
            .unwrap()
    };
    assert_eq!(project_named(third).name, "Third");
    assert_eq!(project_named(second).name, "Renamed");
    assert_eq!(project_named(second).archived_at, None);
    assert!(project_named(first).archived_at.is_some());
}

#[test]
fn project_list_change_pages_reject_invalid_bounds_and_cursors() {
    let directory = TempDir::new().unwrap();
    let store = Store::open(directory.path().join("hull.sqlite3")).unwrap();
    assert!(
        store
            .project_list_changes_after(EventCursor::ZERO, 0)
            .is_err()
    );
    assert!(
        store
            .project_list_changes_after(EventCursor::ZERO, MAX_PROJECT_LIST_CHANGE_PAGE_SIZE + 1)
            .is_err()
    );
    assert!(
        store
            .project_list_changes_after(EventCursor::new(i64::MAX as u64 + 1), 1)
            .is_err()
    );
    assert!(matches!(
        store.project_list_changes_after(EventCursor::new(1), 1),
        Err(StoreError::InvalidProjectListCursor)
    ));
    assert!(matches!(
        store.project_list_changes_through(EventCursor::ZERO, EventCursor::new(1), 1),
        Err(StoreError::InvalidProjectListCursor)
    ));
}

#[path = "away.rs"]
mod away;
#[path = "briefing_authorization.rs"]
mod briefing_authorization;
#[path = "decisions.rs"]
mod decisions;
#[path = "project_recently_done.rs"]
mod project_recently_done;
#[path = "project_roster.rs"]
mod project_roster;
#[path = "project_tree.rs"]
mod project_tree;
#[path = "restart_recovery.rs"]
mod restart_recovery;
#[path = "seat_lifecycle.rs"]
mod seat_lifecycle;
#[path = "seat_lifecycle_races.rs"]
mod seat_lifecycle_races;
#[path = "seat_start.rs"]
mod seat_start;
#[path = "seat_todo.rs"]
mod seat_todo;
#[path = "seat_view_acceptance.rs"]
mod seat_view_acceptance;
#[path = "transaction_replay.rs"]
mod transaction_replay;
#[path = "transactions.rs"]
mod transactions;
#[path = "user_model.rs"]
mod user_model;
#[path = "wake_and_write_recovery.rs"]
mod wake_and_write_recovery;
#[path = "workflows.rs"]
mod workflows;
