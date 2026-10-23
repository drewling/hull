use chrono::{Duration as ChronoDuration, Utc};
use fs4::FileExt;
use hull_core::{
    CommandId, ContentHash, ProjectId, ProjectRelativePath, QueueItemId, SeatId, SourceRevision,
    TaskId, Timestamp,
};
use hull_store::{SeatLifecycleState, Store, StoreError};
use serde::de::DeserializeOwned;
use std::{
    env,
    fs::OpenOptions,
    path::Path,
    process::{Command, Stdio},
    sync::{Arc, Barrier, mpsc},
    thread,
    time::Duration,
};
use tempfile::TempDir;

const MODE: &str = "HULL_F6_STORE_CONCURRENCY_MODE";
const DATABASE: &str = "HULL_F6_STORE_CONCURRENCY_DATABASE";
const PROJECT: &str = "HULL_F6_STORE_CONCURRENCY_PROJECT";
const SEAT: &str = "HULL_F6_STORE_CONCURRENCY_SEAT";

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
        ContentHash::sha256(b"F6 Store concurrency acceptance"),
    )
}

fn expiry() -> Timestamp {
    Timestamp::from_utc(Utc::now() + ChronoDuration::hours(1))
}

fn open_store(directory: &TempDir) -> Store {
    Store::open(directory.path().join("f6-concurrency.sqlite3")).unwrap()
}

fn child_command(mode: &str, database: &Path) -> Command {
    let mut command = Command::new(env::current_exe().expect("integration-test executable"));
    command
        .arg("--exact")
        .arg("f6_store_concurrency_child")
        .arg("--nocapture")
        .env(MODE, mode)
        .env(DATABASE, database);
    command
}

fn deserialize_env<T: DeserializeOwned>(name: &str) -> T {
    serde_json::from_str(&env::var(name).expect("child identity environment variable"))
        .expect("child identity is valid JSON")
}

fn set_lifecycle(
    store: &Store,
    project: ProjectId,
    seat: SeatId,
    revision: u64,
    state: SeatLifecycleState,
    fence: hull_core::OwnerFence,
) -> Result<hull_store::CommitReceipt, StoreError> {
    store.set_seat_lifecycle(
        CommandId::new(),
        project,
        seat,
        revision,
        state,
        Timestamp::now(),
        source_revision(),
        fence,
    )
}

fn seed_project_with_seat(store: &Store) -> (ProjectId, SeatId, TaskId) {
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    store
        .create_project(CommandId::new(), project, "F6 Store concurrency")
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

fn seed_project_with_two_owned_seats(store: &Store) -> TwoSeatFixture {
    let project = ProjectId::new();
    store
        .create_project(CommandId::new(), project, "concurrent Store writes")
        .unwrap();
    let first_seat = SeatId::new();
    let second_seat = SeatId::new();
    for seat in [first_seat, second_seat] {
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
    let first_fence = store
        .acquire_owner(first_seat, "f6-clone-a", expiry())
        .unwrap()
        .fence;
    let second_fence = store
        .acquire_owner(second_seat, "f6-clone-b", expiry())
        .unwrap()
        .fence;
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
fn f6_store_concurrency_child() {
    let Ok(mode) = env::var(MODE) else {
        return;
    };
    let database = env::var(DATABASE).expect("database path is set");
    match mode.as_str() {
        "open-while-coordinator-live" => match Store::open_with_lock_wait(database, Duration::ZERO)
        {
            Err(StoreError::CoordinatorAlreadyRunning) => {
                println!("F6_SECOND_COORDINATOR_REJECTED");
            }
            Err(error) => panic!("expected coordinator exclusion, got {error:?}"),
            Ok(_store) => panic!("second process acquired an active coordinator"),
        },
        "sequential-writer" => {
            let project: ProjectId = deserialize_env(PROJECT);
            let seat: SeatId = deserialize_env(SEAT);
            let store = Store::open(database).expect("child opens after parent releases Store");
            let fence = store
                .acquire_owner(seat, "f6-sequential-child", expiry())
                .expect("child acquires a fresh owner fence")
                .fence;
            let before = store.startup_snapshot(project, 100).unwrap();
            assert_eq!(before.seats.len(), 1);
            assert_eq!(before.seats[0].revision, 1);
            assert_eq!(before.seats[0].state, SeatLifecycleState::IdlePending);
            let cursor = store.snapshot(project).unwrap().cursor;

            assert!(matches!(
                set_lifecycle(&store, project, seat, 0, SeatLifecycleState::Awake, fence),
                Err(StoreError::RevisionConflict)
            ));
            assert_eq!(store.snapshot(project).unwrap().cursor, cursor);
            let unchanged = store.startup_snapshot(project, 100).unwrap();
            assert_eq!(unchanged.seats[0].revision, 1);
            assert_eq!(unchanged.seats[0].state, SeatLifecycleState::IdlePending);

            set_lifecycle(&store, project, seat, 1, SeatLifecycleState::Awake, fence)
                .expect("fresh revision commits after stale CAS rejection");
            let after = store.startup_snapshot(project, 100).unwrap();
            assert_eq!(after.seats[0].revision, 2);
            assert_eq!(after.seats[0].state, SeatLifecycleState::Awake);
            println!("F6_SEQUENTIAL_CHILD_CAS_OK");
        }
        other => panic!("unknown child mode: {other}"),
    }
}

#[test]
fn cloned_store_handles_interleave_independent_writes_without_lost_updates() {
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
    let starting_cursor = store.snapshot(project).unwrap().cursor;
    let barrier = Arc::new(Barrier::new(3));

    let outcomes = std::thread::scope(|scope| {
        let first_store = store.clone();
        let first_barrier = Arc::clone(&barrier);
        let first = scope.spawn(move || {
            first_barrier.wait();
            set_lifecycle(
                &first_store,
                project,
                first_seat,
                0,
                SeatLifecycleState::IdlePending,
                first_fence,
            )
        });
        let second_store = store.clone();
        let second_barrier = Arc::clone(&barrier);
        let second = scope.spawn(move || {
            second_barrier.wait();
            set_lifecycle(
                &second_store,
                project,
                second_seat,
                0,
                SeatLifecycleState::IdlePending,
                second_fence,
            )
        });
        barrier.wait();
        [first.join().unwrap(), second.join().unwrap()]
    });
    assert!(outcomes.iter().all(Result::is_ok));

    let snapshot = store.startup_snapshot(project, 100).unwrap();
    assert_eq!(snapshot.seats.len(), 2);
    assert!(snapshot.seats.iter().all(|seat| seat.revision == 1));
    assert_eq!(
        store
            .events_after(project, starting_cursor, 10)
            .unwrap()
            .events
            .len(),
        2,
        "both concurrent clone-handle commits must be present"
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
        0,
        SeatLifecycleState::IdlePending,
        first_fence,
    )
    .unwrap();
    set_lifecycle(
        &store,
        project,
        second_seat,
        0,
        SeatLifecycleState::IdlePending,
        second_fence,
    )
    .unwrap();
    let cursor = store.snapshot(project).unwrap().cursor;
    let outcomes = race_lifecycle_writers(
        &store,
        project,
        first_seat,
        1,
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
        2
    );
    assert_eq!(
        final_snapshot
            .seats
            .iter()
            .find(|seat| seat.seat == second_seat)
            .unwrap()
            .revision,
        1,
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
    let database = directory.path().join("f6-concurrency.sqlite3");
    let coordinator = Store::open(&database).unwrap();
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
    assert!(String::from_utf8_lossy(&output.stdout).contains("F6_SECOND_COORDINATOR_REJECTED"));
    coordinator.verify_durability().unwrap();
}

#[test]
fn sequential_second_process_rejects_stale_cas_then_preserves_both_commits() {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("f6-concurrency.sqlite3");
    let store = Store::open(&database).unwrap();
    let (project, seat, _task) = seed_project_with_seat(&store);
    let initial_fence = store
        .acquire_owner(seat, "f6-parent", expiry())
        .unwrap()
        .fence;
    store
        .set_seat_lifecycle(
            CommandId::new(),
            project,
            seat,
            0,
            SeatLifecycleState::IdlePending,
            Timestamp::now(),
            source_revision(),
            initial_fence,
        )
        .unwrap();
    store.release_owner(initial_fence, "f6-parent").unwrap();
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
    assert!(String::from_utf8_lossy(&output.stdout).contains("F6_SEQUENTIAL_CHILD_CAS_OK"));

    let reopened = Store::open(&database).unwrap();
    let snapshot = reopened.startup_snapshot(project, 100).unwrap();
    assert_eq!(snapshot.seats.len(), 1);
    assert_eq!(snapshot.seats[0].revision, 2);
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

#[test]
fn store_open_retries_after_transient_coordinator_lock_contention() {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("transient-lock.sqlite3");
    let mut lock_path = database.as_os_str().to_os_string();
    lock_path.push(".lock");
    let lock_file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(lock_path)
        .unwrap();
    let (locked_sender, locked_receiver) = mpsc::channel();

    let lock_holder = thread::spawn(move || {
        FileExt::try_lock(&lock_file).expect("helper thread acquires coordinator lock");
        locked_sender.send(()).unwrap();
        thread::sleep(Duration::from_millis(100));
        drop(lock_file);
    });
    locked_receiver
        .recv()
        .expect("helper thread signals after acquiring coordinator lock");

    let store = Store::open(&database);
    lock_holder.join().unwrap();
    assert!(
        store.is_ok(),
        "Store::open should retry until a transient coordinator lock is released"
    );
}

#[test]
fn store_open_returns_coordinator_error_when_nonzero_lock_wait_expires() {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("held-lock-timeout.sqlite3");
    let mut lock_path = database.as_os_str().to_os_string();
    lock_path.push(".lock");
    let lock_file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(lock_path)
        .unwrap();
    let (locked_sender, locked_receiver) = mpsc::channel();
    let (release_sender, release_receiver) = mpsc::channel();

    let lock_holder = thread::spawn(move || {
        FileExt::try_lock(&lock_file).expect("helper thread acquires coordinator lock");
        locked_sender.send(()).unwrap();
        release_receiver
            .recv()
            .expect("test releases coordinator lock after observing open result");
        drop(lock_file);
    });
    locked_receiver
        .recv()
        .expect("helper thread signals after acquiring coordinator lock");

    let lock_wait = Duration::from_millis(50);
    let database_for_open = database.clone();
    let (result_sender, result_receiver) = mpsc::channel();
    let opener = thread::spawn(move || {
        let started = std::time::Instant::now();
        let rejected = matches!(
            Store::open_with_lock_wait(database_for_open, lock_wait),
            Err(StoreError::CoordinatorAlreadyRunning)
        );
        result_sender.send((rejected, started.elapsed())).unwrap();
    });

    let result_before_release = result_receiver.recv_timeout(Duration::from_secs(2));
    release_sender
        .send(())
        .expect("release helper lock after observing bounded open result");
    lock_holder.join().unwrap();

    let returned_while_locked = result_before_release.is_ok();
    let (rejected, elapsed) = match result_before_release {
        Ok(result) => result,
        Err(_) => result_receiver
            .recv_timeout(Duration::from_secs(2))
            .expect("open thread exits after helper releases coordinator lock"),
    };
    opener.join().unwrap();

    assert!(
        returned_while_locked,
        "open_with_lock_wait must stop waiting while the coordinator lock is still held"
    );
    assert!(
        rejected,
        "open_with_lock_wait should report CoordinatorAlreadyRunning when its wait expires"
    );
    assert!(
        elapsed >= lock_wait,
        "open_with_lock_wait should honor the requested wait before returning"
    );
}
