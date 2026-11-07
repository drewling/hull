use hull_core::{
    Actor, CommandId, ContentHash, ControlHolderId, EventCursor, ProjectId, SeatControlOutcome,
    SeatControlReason, SeatId, Timestamp,
};
use hull_store::{
    AcquireSeatControlInput, CommitReceipt, HumanControlLease, MAX_PROJECT_LIST_CHANGE_PAGE_SIZE,
    OwnerLease, ReleaseSeatControlInput, RequestSeatControlInput, Store, StoreError,
};
use tempfile::TempDir;

fn open_store(directory: &TempDir) -> Store {
    Store::open(directory.path().join("hull.sqlite3")).expect("Store opens")
}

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
    store.acquire_owner(project, seat, holder, expires_at)
}

fn test_owner_fence(
    store: &Store,
    project: ProjectId,
    seat: SeatId,
    holder: &str,
) -> hull_core::OwnerFence {
    test_acquire_owner(
        store,
        project,
        seat,
        holder,
        Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(5)),
    )
    .unwrap()
    .fence
}

fn test_release_owner(
    store: &Store,
    project: ProjectId,
    fence: hull_core::OwnerFence,
    holder: &str,
) -> Result<(), StoreError> {
    store.release_owner(project, fence, holder)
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
    let snapshot = store.startup_snapshot(project, 500)?;
    let expected_control_revision = snapshot
        .human_control_leases
        .iter()
        .find(|lease| lease.seat == seat)
        .map_or(0, |lease| lease.control_revision);
    test_set_seat_lifecycle_checked(
        store,
        command_id,
        project,
        seat,
        expected_revision,
        state,
        last_activity_utc,
        source_revision,
        fence,
        hull_store::LifecyclePreconditions {
            expected_snapshot_cursor: snapshot.cursor,
            expected_control_revision,
            now: Timestamp::now(),
        },
    )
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
    store.set_seat_lifecycle_checked(
        command_id,
        project,
        seat,
        expected_revision,
        state,
        last_activity_utc,
        source_revision,
        fence,
        preconditions,
    )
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
    store.defer_wake(
        command_id,
        project,
        wake,
        expected_revision,
        next_attempt_at,
        failure,
    )
}

fn test_stop_wake(
    store: &Store,
    command_id: CommandId,
    project: ProjectId,
    wake: hull_core::WakeId,
    expected_revision: u64,
    reason: hull_store::WakeStopReason,
) -> Result<CommitReceipt, StoreError> {
    store.stop_wake(command_id, project, wake, expected_revision, reason)
}

fn test_mark_wake_delivered(
    store: &Store,
    wake: hull_core::WakeId,
    project: ProjectId,
) -> Result<(), StoreError> {
    store.mark_wake_delivered(project, wake)
}

fn test_set_human_control_lease(
    store: &Store,
    command_id: CommandId,
    project: ProjectId,
    seat: SeatId,
    expected_revision: u64,
    lease: Option<HumanControlLease>,
) -> Result<CommitReceipt, StoreError> {
    store.set_human_control_lease(command_id, project, seat, expected_revision, lease)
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
fn nonquiescent_control_request_is_replayed_without_granting_custody() {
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
}

#[test]
fn seat_control_handback_releases_durable_control_state() {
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
        "replayed acquisition did not retain a valid lease"
    );

    let released = store.release_seat_control(release_command, input).unwrap();
    assert_eq!(released.outcome, SeatControlOutcome::Released);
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
