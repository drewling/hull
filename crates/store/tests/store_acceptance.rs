#![allow(dead_code, unused_imports)]
use hull_core::{
    Actor, CommandId, ContentHash, ControlHolderId, DeliveryPolicy, EventCursor, ProjectId, SeatId, Timestamp,
};
use hull_store::{
    AcquireSeatControlInput, CommitReceipt, HumanControlLease,
    OwnerLease, RecoveryStart, RequestSeatControlInput, Store, StoreError,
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













#[path = "away.rs"]
mod away;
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
