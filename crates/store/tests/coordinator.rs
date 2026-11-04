use chrono::{Duration as ChronoDuration, Utc};
use hull_core::{
    CommandId, ContentHash, ProjectId, ProjectRelativePath, QueueItemId, SeatId, SourceRevision,
    TaskId, Timestamp,
};
use hull_store::{OwnerLease, SeatLifecycleState, Store, StoreError};
use serde::de::DeserializeOwned;
use std::{
    env,
    path::Path,
    process::{Command, Stdio},
    sync::{Arc, Barrier},
    time::Duration,
};
use tempfile::TempDir;

const MODE: &str = "HULL_STORE_COORDINATOR_MODE";
const DATABASE: &str = "HULL_STORE_COORDINATOR_DATABASE";
const PROJECT: &str = "HULL_STORE_COORDINATOR_PROJECT";
const SEAT: &str = "HULL_STORE_COORDINATOR_SEAT";

struct TwoSeatFixture {
    project: ProjectId,
    first_seat: SeatId,
    second_seat: SeatId,
    first_fence: hull_core::OwnerFence,
    second_fence: hull_core::OwnerFence,
}

fn source_revision() -> SourceRevision {
    SourceRevision::new(
        ProjectRelativePath::new("instructions.md").unwrap(),
        ContentHash::sha256(b"Store coordinator race fixture"),
    )
}

fn expiry() -> Timestamp {
    Timestamp::from_utc(Utc::now() + ChronoDuration::hours(1))
}

fn acquire_owner(store: &Store, project: ProjectId, seat: SeatId, holder: &str) -> OwnerLease {
    store
        .acquire_owner(project, seat, holder, expiry())
        .unwrap()
}

fn release_owner(store: &Store, project: ProjectId, fence: hull_core::OwnerFence, holder: &str) {
    store.release_owner(project, fence, holder).unwrap();
}

fn open_store(directory: &TempDir) -> Store {
    Store::open(directory.path().join("coordinator-concurrency.sqlite3")).unwrap()
}

fn child_command(mode: &str, database: &Path) -> Command {
    let mut command = Command::new(env::current_exe().expect("integration-test executable"));
    command
        .arg("--exact")
        .arg("coordinator_child")
        .arg("--nocapture")
        .env(MODE, mode)
        .env(DATABASE, database);
    command
}

fn deserialize_env<T: DeserializeOwned>(name: &str) -> T {
    serde_json::from_str(&env::var(name).expect("child identity environment variable"))
        .expect("child identity is valid JSON")
}

fn lifecycle_preconditions(
    snapshot: &hull_store::StartupSnapshot,
    seat: SeatId,
    now: Timestamp,
) -> hull_store::LifecyclePreconditions {
    let expected_control_revision = snapshot
        .human_control_leases
        .iter()
        .find(|lease| lease.seat == seat)
        .map_or(0, |lease| lease.control_revision);
    hull_store::LifecyclePreconditions {
        expected_snapshot_cursor: snapshot.cursor,
        expected_control_revision,
        now,
    }
}

fn set_lifecycle(
    store: &Store,
    project: ProjectId,
    seat: SeatId,
    revision: u64,
    state: SeatLifecycleState,
    fence: hull_core::OwnerFence,
) -> Result<hull_store::CommitReceipt, StoreError> {
    let snapshot = store.startup_snapshot(project, 500)?;
    set_lifecycle_with_preconditions(
        store,
        project,
        seat,
        revision,
        state,
        fence,
        lifecycle_preconditions(&snapshot, seat, Timestamp::now()),
    )
}

fn set_lifecycle_with_preconditions(
    store: &Store,
    project: ProjectId,
    seat: SeatId,
    revision: u64,
    state: SeatLifecycleState,
    fence: hull_core::OwnerFence,
    preconditions: hull_store::LifecyclePreconditions,
) -> Result<hull_store::CommitReceipt, StoreError> {
    store.set_seat_lifecycle_checked(
        CommandId::new(),
        project,
        seat,
        revision,
        state,
        preconditions.now,
        source_revision(),
        fence,
        preconditions,
    )
}

fn seed_project_with_seat(store: &Store) -> (ProjectId, SeatId, TaskId) {
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    store
        .create_project(CommandId::new(), project, "Store coordinator")
        .unwrap();
    store
        .create_seat(CommandId::new(), project, seat, "Coordinator", "Worker")
        .unwrap();
    store
        .create_task(
            CommandId::new(),
            project,
            task,
            "CAS test task",
            QueueItemId::new(),
            seat,
        )
        .unwrap();
    (project, seat, task)
}

#[test]
fn recovery_owner_replacement_requires_the_exact_observed_lease() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let (project, seat, _) = seed_project_with_seat(&store);
    let original = acquire_owner(&store, project, seat, "prior-owner");
    let replacement_expiry = expiry();

    assert!(matches!(
        store.replace_owner_during_recovery(
            project,
            &original,
            "different-holder",
            "recovery-holder",
            replacement_expiry,
        ),
        Err(StoreError::StaleFence)
    ));

    let replacement = store
        .replace_owner_during_recovery(
            project,
            &original,
            "prior-owner",
            "recovery-holder",
            replacement_expiry,
        )
        .unwrap();
    assert!(replacement.fence.generation > original.fence.generation);
    assert!(matches!(
        store.replace_owner_during_recovery(
            project,
            &original,
            "prior-owner",
            "second-recovery-holder",
            replacement_expiry,
        ),
        Err(StoreError::StaleFence)
    ));
}

fn seed_project_with_two_owned_seats(store: &Store) -> TwoSeatFixture {
    let project = ProjectId::new();
    store
        .create_project(CommandId::new(), project, "concurrent Store writes")
        .unwrap();
    let first_seat = SeatId::new();
    let second_seat = SeatId::new();
    for seat in [first_seat, second_seat] {
        store
            .create_seat(CommandId::new(), project, seat, "Coordinator", "Worker")
            .unwrap();
        store
            .create_task(
                CommandId::new(),
                project,
                TaskId::new(),
                "concurrent task",
                QueueItemId::new(),
                seat,
            )
            .unwrap();
    }
    let first_fence = acquire_owner(store, project, first_seat, "coordinator-clone-a").fence;
    let second_fence = acquire_owner(store, project, second_seat, "coordinator-clone-b").fence;
    TwoSeatFixture {
        project,
        first_seat,
        second_seat,
        first_fence,
        second_fence,
    }
}

fn race_lifecycle_writers(
    store: &Store,
    project: ProjectId,
    seat: SeatId,
    revision: u64,
    first_state: SeatLifecycleState,
    second_state: SeatLifecycleState,
    fence: hull_core::OwnerFence,
) -> [Result<hull_store::CommitReceipt, StoreError>; 2] {
    let barrier = Arc::new(Barrier::new(3));
    std::thread::scope(|scope| {
        let first_store = store.clone();
        let first_barrier = Arc::clone(&barrier);
        let first = scope.spawn(move || {
            first_barrier.wait();
            set_lifecycle(&first_store, project, seat, revision, first_state, fence)
        });
        let second_store = store.clone();
        let second_barrier = Arc::clone(&barrier);
        let second = scope.spawn(move || {
            second_barrier.wait();
            set_lifecycle(&second_store, project, seat, revision, second_state, fence)
        });
        barrier.wait();
        [first.join().unwrap(), second.join().unwrap()]
    })
}

#[test]
fn coordinator_child() {
    let Ok(mode) = env::var(MODE) else {
        return;
    };
    let database = env::var(DATABASE).expect("database path is set");
    match mode.as_str() {
        "open-while-coordinator-live" => match Store::open_with_lock_wait(database, Duration::ZERO)
        {
            Err(StoreError::CoordinatorAlreadyRunning) => {
                println!("STORE_COORDINATOR_SECOND_COORDINATOR_REJECTED");
            }
            Err(error) => panic!("expected coordinator exclusion, got {error:?}"),
            Ok(_store) => panic!("second process acquired an active coordinator"),
        },
        "sequential-writer" => {
            let project: ProjectId = deserialize_env(PROJECT);
            let seat: SeatId = deserialize_env(SEAT);
            let store = Store::open(database).expect("child opens after parent releases Store");
            let fence = acquire_owner(&store, project, seat, "coordinator-sequential-child").fence;
            let before = store.startup_snapshot(project, 100).unwrap();
            assert_eq!(before.seats.len(), 1);
            assert_eq!(before.seats[0].revision, 2);
            assert_eq!(before.seats[0].state, SeatLifecycleState::IdlePending);
            let cursor = store.snapshot(project).unwrap().cursor;

            assert!(matches!(
                set_lifecycle(&store, project, seat, 1, SeatLifecycleState::Awake, fence),
                Err(StoreError::RevisionConflict)
            ));
            assert_eq!(store.snapshot(project).unwrap().cursor, cursor);
            let unchanged = store.startup_snapshot(project, 100).unwrap();
            assert_eq!(unchanged.seats[0].revision, 2);
            assert_eq!(unchanged.seats[0].state, SeatLifecycleState::IdlePending);

            set_lifecycle(&store, project, seat, 2, SeatLifecycleState::Awake, fence)
                .expect("fresh revision commits after stale CAS rejection");
            let after = store.startup_snapshot(project, 100).unwrap();
            assert_eq!(after.seats[0].revision, 3);
            assert_eq!(after.seats[0].state, SeatLifecycleState::Awake);
            println!("STORE_COORDINATOR_SEQUENTIAL_CHILD_CAS_OK");
        }
        other => panic!("unknown child mode: {other}"),
    }
}

#[test]
fn concurrent_cloned_store_lifecycle_writers_reject_a_stale_project_cursor() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let fixture = seed_project_with_two_owned_seats(&store);
    let TwoSeatFixture {
        project,
        first_seat,
        second_seat,
        first_fence,
        second_fence,
    } = fixture;
    let snapshot = store.startup_snapshot(project, 500).unwrap();
    let starting_cursor = snapshot.cursor;
    let now = Timestamp::now();
    let first_preconditions = lifecycle_preconditions(&snapshot, first_seat, now);
    let second_preconditions = lifecycle_preconditions(&snapshot, second_seat, now);
    let barrier = Arc::new(Barrier::new(3));

    let outcomes = std::thread::scope(|scope| {
        let first_store = store.clone();
        let first_barrier = Arc::clone(&barrier);
        let first = scope.spawn(move || {
            first_barrier.wait();
            set_lifecycle_with_preconditions(
                &first_store,
                project,
                first_seat,
                1,
                SeatLifecycleState::IdlePending,
                first_fence,
                first_preconditions,
            )
        });
        let second_store = store.clone();
        let second_barrier = Arc::clone(&barrier);
        let second = scope.spawn(move || {
            second_barrier.wait();
            set_lifecycle_with_preconditions(
                &second_store,
                project,
                second_seat,
                1,
                SeatLifecycleState::IdlePending,
                second_fence,
                second_preconditions,
            )
        });
        barrier.wait();
        [first.join().unwrap(), second.join().unwrap()]
    });
    assert_eq!(outcomes.iter().filter(|result| result.is_ok()).count(), 1);
    assert_eq!(
        outcomes
            .iter()
            .filter(|result| matches!(result, Err(StoreError::RevisionConflict)))
            .count(),
        1,
        "the second checked write must reject the stale project snapshot cursor"
    );

    let snapshot = store.startup_snapshot(project, 100).unwrap();
    assert_eq!(snapshot.seats.len(), 2);
    assert_eq!(
        snapshot
            .seats
            .iter()
            .filter(|seat| seat.revision == 2)
            .count(),
        1,
        "only the write based on the current project cursor commits"
    );
    assert_eq!(
        snapshot
            .seats
            .iter()
            .filter(|seat| seat.revision == 1)
            .count(),
        1,
        "the rejected operation leaves the other seat unchanged"
    );
    assert_eq!(
        store
            .events_after(project, starting_cursor, 10)
            .unwrap()
            .events
            .len(),
        1,
        "the stale checked write must not append a lifecycle event"
    );
}

#[test]
fn same_revision_cloned_handle_writers_have_one_cas_winner_without_lost_updates() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let TwoSeatFixture {
        project,
        first_seat,
        second_seat,
        first_fence,
        second_fence,
    } = seed_project_with_two_owned_seats(&store);
    set_lifecycle(
        &store,
        project,
        first_seat,
        1,
        SeatLifecycleState::IdlePending,
        first_fence,
    )
    .unwrap();
    set_lifecycle(
        &store,
        project,
        second_seat,
        1,
        SeatLifecycleState::IdlePending,
        second_fence,
    )
    .unwrap();
    let cursor = store.snapshot(project).unwrap().cursor;
    let outcomes = race_lifecycle_writers(
        &store,
        project,
        first_seat,
        2,
        SeatLifecycleState::Awake,
        SeatLifecycleState::IdlePending,
        first_fence,
    );
    assert_eq!(outcomes.iter().filter(|result| result.is_ok()).count(), 1);
    assert_eq!(
        outcomes
            .iter()
            .filter(|result| matches!(result, Err(StoreError::RevisionConflict)))
            .count(),
        1
    );
    let final_snapshot = store.startup_snapshot(project, 100).unwrap();
    assert_eq!(final_snapshot.seats.len(), 2);
    assert_eq!(
        final_snapshot
            .seats
            .iter()
            .find(|seat| seat.seat == first_seat)
            .unwrap()
            .revision,
        3
    );
    assert_eq!(
        final_snapshot
            .seats
            .iter()
            .find(|seat| seat.seat == second_seat)
            .unwrap()
            .revision,
        2,
        "the unrelated concurrent seat update must not be lost"
    );
    assert_eq!(
        store
            .events_after(project, cursor, 10)
            .unwrap()
            .events
            .len(),
        1,
        "only the winning CAS may append a lifecycle event"
    );
}

#[test]
fn independent_store_open_is_rejected_in_process_and_from_second_process() {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("coordinator-concurrency.sqlite3");
    let _coordinator = Store::open(&database).unwrap();
    assert!(matches!(
        Store::open_with_lock_wait(&database, Duration::ZERO),
        Err(StoreError::CoordinatorAlreadyRunning)
    ));

    let output = child_command("open-while-coordinator-live", &database)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .expect("launch second process against live coordinator");
    assert!(
        output.status.success(),
        "second process should observe exclusive coordinator behavior; stderr={}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        String::from_utf8_lossy(&output.stdout)
            .contains("STORE_COORDINATOR_SECOND_COORDINATOR_REJECTED")
    );
}

#[cfg(unix)]
#[test]
fn coordinator_lock_cannot_be_bypassed_with_database_symlink() {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("coordinator.sqlite3");
    let alias = directory.path().join("database-alias.sqlite3");
    let _coordinator = Store::open(&database).unwrap();
    std::os::unix::fs::symlink(&database, &alias).unwrap();

    let output = child_command("open-while-coordinator-live", &alias)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .expect("launch second process through database symlink");
    assert!(
        output.status.success(),
        "a symlink alias must resolve to the active coordinator lock; stderr={}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        String::from_utf8_lossy(&output.stdout)
            .contains("STORE_COORDINATOR_SECOND_COORDINATOR_REJECTED")
    );
}

#[cfg(unix)]
#[test]
fn coordinator_lock_resolves_dangling_database_symlink_before_creation() {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("coordinator.sqlite3");
    let alias = directory.path().join("database-alias.sqlite3");
    std::os::unix::fs::symlink(&database, &alias).unwrap();
    let _coordinator = Store::open(&alias).unwrap();

    let output = child_command("open-while-coordinator-live", &database)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .expect("launch second process through the canonical database path");
    assert!(
        output.status.success(),
        "a dangling symlink must lock its future database target; stderr={}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        String::from_utf8_lossy(&output.stdout)
            .contains("STORE_COORDINATOR_SECOND_COORDINATOR_REJECTED")
    );
}

#[test]
fn sequential_second_process_rejects_stale_cas_then_preserves_both_commits() {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("coordinator-concurrency.sqlite3");
    let store = Store::open(&database).unwrap();
    let (project, seat, _task) = seed_project_with_seat(&store);
    let initial_fence = acquire_owner(&store, project, seat, "coordinator-parent").fence;
    set_lifecycle(
        &store,
        project,
        seat,
        1,
        SeatLifecycleState::IdlePending,
        initial_fence,
    )
    .unwrap();
    release_owner(&store, project, initial_fence, "coordinator-parent");
    let first_cursor = store.snapshot(project).unwrap().cursor;
    drop(store);

    let output = child_command("sequential-writer", &database)
        .env(PROJECT, serde_json::to_string(&project).unwrap())
        .env(SEAT, serde_json::to_string(&seat).unwrap())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .expect("start sequential second-process writer");
    assert!(
        output.status.success(),
        "second process should reject stale CAS and commit the refreshed revision; stderr={}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        String::from_utf8_lossy(&output.stdout)
            .contains("STORE_COORDINATOR_SEQUENTIAL_CHILD_CAS_OK")
    );

    let reopened = Store::open(&database).unwrap();
    let snapshot = reopened.startup_snapshot(project, 100).unwrap();
    assert_eq!(snapshot.seats.len(), 1);
    assert_eq!(snapshot.seats[0].revision, 3);
    assert_eq!(snapshot.seats[0].state, SeatLifecycleState::Awake);
    assert_eq!(
        reopened
            .events_after(project, first_cursor, 10)
            .unwrap()
            .events
            .len(),
        1,
        "the successful second-process write should add one event; stale CAS adds none"
    );
}
