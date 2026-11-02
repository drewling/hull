use hull_core::{
    CommandId, ContentHash, DeliveryPolicy, ProjectId, ProjectRelativePath, QueueItemId,
    RunContext, RunId, Scope, SeatId, SeatLifecycleState, SourceRevision, TaskId, Timestamp,
    ViewAvailability,
};
use hull_store::{CreateWorkInput, EnsureNativeSeatInput, Store};
use rusqlite::{Connection, params};
use std::path::Path;
use tempfile::TempDir;

fn make_policy_unknown(database: &Path, project: ProjectId, seat: SeatId, null_policy: bool) {
    let connection = Connection::open(database).unwrap();
    let affected = if null_policy {
        connection
            .execute(
                "UPDATE seat_delivery_controls SET desired_policy=NULL WHERE project_id=?1 AND seat_id=?2",
                params![project.to_string(), seat.to_string()],
            )
            .unwrap()
    } else {
        connection
            .execute(
                "DELETE FROM seat_delivery_controls WHERE project_id=?1 AND seat_id=?2",
                params![project.to_string(), seat.to_string()],
            )
            .unwrap()
    };
    if null_policy {
        assert_eq!(affected, 1);
    }
}

fn set_automatic_policy(store: &Store, project: ProjectId, seat: SeatId) {
    store
        .set_seat_delivery_policy(
            CommandId::new(),
            project,
            seat,
            None,
            0,
            DeliveryPolicy::Automatic,
        )
        .unwrap();
}

fn begin_test_run(store: &Store, project: ProjectId, seat: SeatId) {
    let task = TaskId::new();
    store
        .create_work(CreateWorkInput {
            command_id: CommandId::new(),
            task,
            scope: Scope::new(project, None, None).unwrap(),
            title: "Active work".to_owned(),
            outcome: "The active run remains durable".to_owned(),
            done_condition: "The run is admitted".to_owned(),
            first_obligation: QueueItemId::new(),
            owner: seat,
            source_revision: None,
        })
        .unwrap();
    let operation = store.begin_project_operation(project).unwrap();
    let operation_ref = operation.as_ref();
    let lease = store
        .acquire_owner(
            seat,
            "seat-start-test",
            Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(5)),
            &operation_ref,
        )
        .unwrap();
    let source = SourceRevision::new(
        ProjectRelativePath::new("instructions.md").unwrap(),
        ContentHash::sha256(b"pinned instructions"),
    );
    store
        .begin_run(
            CommandId::new(),
            RunContext::new(
                RunId::new(),
                task,
                Scope::new(project, None, None).unwrap(),
                lease.fence,
                vec![source],
            ),
            &operation_ref,
        )
        .unwrap();
}

#[test]
fn empty_project_start_provisions_one_native_seat_and_replays_its_receipt() {
    let directory = TempDir::new().unwrap();
    let store = Store::open(directory.path().join("hull.sqlite3")).unwrap();
    let project = ProjectId::new();
    store
        .create_project(CommandId::new(), project, "First project")
        .unwrap();
    let request = CommandId::new();
    let candidate = SeatId::new();
    let input = EnsureNativeSeatInput {
        command_id: request,
        project,
        candidate,
        explicitly_selected: None,
    };

    let created = store.ensure_native_seat_for_start(input).unwrap();
    assert_eq!(created.seat, candidate);
    assert!(created.created);

    let snapshot = store.seat_view_snapshot(project, 500).unwrap();
    assert_eq!(snapshot.availability, ViewAvailability::Available(()));
    assert_eq!(snapshot.seats.len(), 1);
    let seat = &snapshot.seats[0];
    assert_eq!(seat.seat, candidate);
    assert_eq!(seat.display_name, "Builder");
    assert_eq!(
        seat.delivery.desired_policy,
        ViewAvailability::Available(DeliveryPolicy::Automatic)
    );
    let lifecycle = store.startup_snapshot(project, 500).unwrap();
    assert_eq!(lifecycle.seats.len(), 1);
    assert_eq!(lifecycle.seats[0].seat, candidate);
    assert_eq!(lifecycle.seats[0].state, SeatLifecycleState::Awake);

    let replayed = store
        .ensure_native_seat_for_start(EnsureNativeSeatInput { ..input })
        .unwrap();
    assert_eq!(replayed, created);
    assert_eq!(
        store.seat_view_snapshot(project, 500).unwrap().seats.len(),
        1
    );
}

#[test]
fn a_second_auto_start_reuses_the_newly_created_idle_seat() {
    let directory = TempDir::new().unwrap();
    let store = Store::open(directory.path().join("hull.sqlite3")).unwrap();
    let project = ProjectId::new();
    store
        .create_project(CommandId::new(), project, "First project")
        .unwrap();

    let first = store
        .ensure_native_seat_for_start(EnsureNativeSeatInput {
            command_id: CommandId::new(),
            project,
            candidate: SeatId::new(),
            explicitly_selected: None,
        })
        .unwrap();
    let second = store
        .ensure_native_seat_for_start(EnsureNativeSeatInput {
            command_id: CommandId::new(),
            project,
            candidate: SeatId::new(),
            explicitly_selected: None,
        })
        .unwrap();

    assert_eq!(second.seat, first.seat);
    assert!(!second.created);
    assert_eq!(
        store.seat_view_snapshot(project, 500).unwrap().seats.len(),
        1
    );
}

#[test]
fn ordinary_created_seat_is_startable_without_policy_repair() {
    let directory = TempDir::new().unwrap();
    let store = Store::open(directory.path().join("hull.sqlite3")).unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    store
        .create_project(CommandId::new(), project, "Ordinary seat")
        .unwrap();
    store
        .create_seat(CommandId::new(), project, seat, "Builder", "assistant")
        .unwrap();

    let snapshot = store.seat_view_snapshot(project, 10).unwrap();
    assert_eq!(
        snapshot.seats[0].delivery.desired_policy,
        ViewAvailability::Available(DeliveryPolicy::Automatic)
    );
    let started = store
        .ensure_native_seat_for_start(EnsureNativeSeatInput {
            command_id: CommandId::new(),
            project,
            candidate: SeatId::new(),
            explicitly_selected: Some(seat),
        })
        .unwrap();
    assert_eq!(started.seat, seat);
    assert!(!started.created);
}

#[test]
fn explicit_selection_never_provisions_another_seat() {
    let directory = TempDir::new().unwrap();
    let store = Store::open(directory.path().join("hull.sqlite3")).unwrap();
    let project = ProjectId::new();
    store
        .create_project(CommandId::new(), project, "Explicit selection")
        .unwrap();

    let result = store.ensure_native_seat_for_start(EnsureNativeSeatInput {
        command_id: CommandId::new(),
        project,
        candidate: SeatId::new(),
        explicitly_selected: Some(SeatId::new()),
    });

    assert!(matches!(
        result,
        Err(hull_store::StoreError::LifecycleBlocked)
    ));
    assert_eq!(
        store.seat_view_snapshot(project, 500).unwrap().seats.len(),
        0
    );
}

#[test]
fn auto_start_provisions_separate_seats_for_separate_projects() {
    let directory = TempDir::new().unwrap();
    let store = Store::open(directory.path().join("hull.sqlite3")).unwrap();
    let first_project = ProjectId::new();
    let second_project = ProjectId::new();
    store
        .create_project(CommandId::new(), first_project, "First")
        .unwrap();
    store
        .create_project(CommandId::new(), second_project, "Second")
        .unwrap();
    let first_candidate = SeatId::new();
    let second_candidate = SeatId::new();

    let first = store
        .ensure_native_seat_for_start(EnsureNativeSeatInput {
            command_id: CommandId::new(),
            project: first_project,
            candidate: first_candidate,
            explicitly_selected: None,
        })
        .unwrap();
    let second = store
        .ensure_native_seat_for_start(EnsureNativeSeatInput {
            command_id: CommandId::new(),
            project: second_project,
            candidate: second_candidate,
            explicitly_selected: None,
        })
        .unwrap();

    assert_eq!(first.seat, first_candidate);
    assert_eq!(second.seat, second_candidate);
    assert_ne!(first.seat, second.seat);
    assert_eq!(
        store
            .seat_view_snapshot(first_project, 500)
            .unwrap()
            .seats
            .len(),
        1
    );
    assert_eq!(
        store
            .seat_view_snapshot(second_project, 500)
            .unwrap()
            .seats
            .len(),
        1
    );
}

#[test]
fn automatic_start_prefers_automatic_and_explicit_paused_selection_can_queue_work() {
    let directory = TempDir::new().unwrap();
    let store = Store::open(directory.path().join("hull.sqlite3")).unwrap();
    let project = ProjectId::new();
    store
        .create_project(CommandId::new(), project, "Paused seat selection")
        .unwrap();
    let paused = SeatId::new();
    let automatic = SeatId::new();
    store
        .create_seat(CommandId::new(), project, paused, "Paused", "assistant")
        .unwrap();
    store
        .create_seat(
            CommandId::new(),
            project,
            automatic,
            "Available",
            "assistant",
        )
        .unwrap();
    store
        .set_seat_delivery_policy(
            CommandId::new(),
            project,
            paused,
            None,
            0,
            DeliveryPolicy::Paused,
        )
        .unwrap();
    let selected = store
        .ensure_native_seat_for_start(EnsureNativeSeatInput {
            command_id: CommandId::new(),
            project,
            candidate: SeatId::new(),
            explicitly_selected: None,
        })
        .unwrap();
    assert_eq!(selected.seat, automatic);
    assert!(!selected.created);

    let explicit = store
        .ensure_native_seat_for_start(EnsureNativeSeatInput {
            command_id: CommandId::new(),
            project,
            candidate: SeatId::new(),
            explicitly_selected: Some(paused),
        })
        .unwrap();
    assert_eq!(explicit.seat, paused);
    assert!(!explicit.created);
}

#[test]
fn missing_or_null_policy_is_not_eligible_for_start() {
    for null_policy in [false, true] {
        let directory = TempDir::new().unwrap();
        let database = directory.path().join("hull.sqlite3");
        let store = Store::open(&database).unwrap();
        let project = ProjectId::new();
        let seat = SeatId::new();
        store
            .create_project(CommandId::new(), project, "Unknown policy")
            .unwrap();
        store
            .create_seat(CommandId::new(), project, seat, "Unknown", "assistant")
            .unwrap();
        if null_policy {
            set_automatic_policy(&store, project, seat);
        }
        make_policy_unknown(&database, project, seat, null_policy);

        let snapshot = store.seat_view_snapshot(project, 500).unwrap();
        assert_eq!(
            snapshot.seats[0].delivery.desired_policy,
            ViewAvailability::Unknown
        );
        for explicitly_selected in [None, Some(seat)] {
            let result = store.ensure_native_seat_for_start(EnsureNativeSeatInput {
                command_id: CommandId::new(),
                project,
                candidate: SeatId::new(),
                explicitly_selected,
            });
            assert!(matches!(
                result,
                Err(hull_store::StoreError::LifecycleBlocked)
            ));
        }
        assert_eq!(
            store.seat_view_snapshot(project, 500).unwrap().seats.len(),
            1
        );
    }
}

#[test]
fn unknown_policy_does_not_allow_provisioning_for_running_seat() {
    for null_policy in [false, true] {
        let directory = TempDir::new().unwrap();
        let database = directory.path().join("hull.sqlite3");
        let store = Store::open(&database).unwrap();
        let project = ProjectId::new();
        let seat = SeatId::new();
        store
            .create_project(CommandId::new(), project, "Running unknown policy")
            .unwrap();
        store
            .create_seat(CommandId::new(), project, seat, "Running", "assistant")
            .unwrap();
        if null_policy {
            set_automatic_policy(&store, project, seat);
        }
        begin_test_run(&store, project, seat);
        make_policy_unknown(&database, project, seat, null_policy);

        let result = store.ensure_native_seat_for_start(EnsureNativeSeatInput {
            command_id: CommandId::new(),
            project,
            candidate: SeatId::new(),
            explicitly_selected: None,
        });
        assert!(matches!(
            result,
            Err(hull_store::StoreError::LifecycleBlocked)
        ));
        assert_eq!(
            store.seat_view_snapshot(project, 500).unwrap().seats.len(),
            1
        );
    }
}

#[test]
fn all_known_running_seats_allow_provisioning_after_run_events() {
    let directory = TempDir::new().unwrap();
    let store = Store::open(directory.path().join("hull.sqlite3")).unwrap();
    let project = ProjectId::new();
    store
        .create_project(CommandId::new(), project, "All seats busy")
        .unwrap();
    let active_seat = SeatId::new();
    store
        .create_seat(
            CommandId::new(),
            project,
            active_seat,
            "Running",
            "assistant",
        )
        .unwrap();
    let before_run_events = store.seat_view_snapshot(project, 500).unwrap();
    assert_eq!(before_run_events.seats.len(), 1);
    begin_test_run(&store, project, active_seat);
    let after_run_events = store.seat_view_snapshot(project, 500).unwrap();
    assert!(after_run_events.cursor > before_run_events.cursor);

    let receipt = store
        .ensure_native_seat_for_start(EnsureNativeSeatInput {
            command_id: CommandId::new(),
            project,
            candidate: SeatId::new(),
            explicitly_selected: None,
        })
        .unwrap();

    assert!(receipt.created);
    assert_ne!(receipt.seat, active_seat);
    assert_eq!(
        store.seat_view_snapshot(project, 500).unwrap().seats.len(),
        2
    );
}

#[test]
fn schema_migration_backfills_only_absent_delivery_controls() {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("hull.sqlite3");
    let store = Store::open(&database).unwrap();
    let project = ProjectId::new();
    let missing = SeatId::new();
    let null_policy = SeatId::new();
    let paused = SeatId::new();
    store
        .create_project(CommandId::new(), project, "Legacy delivery controls")
        .unwrap();
    for seat in [missing, null_policy, paused] {
        store
            .create_seat(CommandId::new(), project, seat, "Legacy seat", "assistant")
            .unwrap();
    }
    set_automatic_policy(&store, project, null_policy);
    store
        .set_seat_delivery_policy(
            CommandId::new(),
            project,
            paused,
            None,
            0,
            DeliveryPolicy::Paused,
        )
        .unwrap();
    let cursor_before_migration = store.seat_view_snapshot(project, 10).unwrap().cursor;
    drop(store);

    let connection = Connection::open(&database).unwrap();
    connection
        .execute(
            "DELETE FROM seat_delivery_controls WHERE project_id=?1 AND seat_id=?2",
            params![project.to_string(), missing.to_string()],
        )
        .unwrap();
    connection
        .execute(
            "UPDATE seat_delivery_controls SET desired_policy=NULL WHERE project_id=?1 AND seat_id=?2",
            params![project.to_string(), null_policy.to_string()],
        )
        .unwrap();
    connection
        .execute_batch(
            "DROP INDEX IF EXISTS one_prepared_patch_mutation_round_per_project; ALTER TABLE project_mutation_snapshots DROP COLUMN patch_new_snapshot; ALTER TABLE project_mutation_snapshots DROP COLUMN patch_after_hash; ALTER TABLE project_mutation_snapshots DROP COLUMN patch_after_exists; ALTER TABLE project_mutation_snapshots DROP COLUMN patch_before_bytes; ALTER TABLE project_mutation_rounds DROP COLUMN patch_member_count; ALTER TABLE project_mutation_rounds DROP COLUMN patch_state;
             ALTER TABLE wake_intents DROP COLUMN continuation_context;
             PRAGMA user_version=51;",
        )
        .unwrap();
    drop(connection);

    let migrated = Store::open(&database).unwrap();
    let snapshot = migrated.seat_view_snapshot(project, 10).unwrap();
    let policy = |seat| {
        snapshot
            .seats
            .iter()
            .find(|view| view.seat == seat)
            .unwrap()
            .delivery
            .desired_policy
            .clone()
    };
    assert_eq!(
        policy(missing),
        ViewAvailability::Available(DeliveryPolicy::Automatic)
    );
    assert_eq!(policy(null_policy), ViewAvailability::Unknown);
    assert_eq!(
        policy(paused),
        ViewAvailability::Available(DeliveryPolicy::Paused)
    );
    assert_eq!(snapshot.cursor, cursor_before_migration);
}

#[test]
fn archived_project_start_does_not_provision_a_seat() {
    let directory = TempDir::new().unwrap();
    let store = Store::open(directory.path().join("hull.sqlite3")).unwrap();
    let project = ProjectId::new();
    store
        .create_project(CommandId::new(), project, "Archived")
        .unwrap();
    store
        .set_project_archived(CommandId::new(), project, true)
        .unwrap();

    let result = store.ensure_native_seat_for_start(EnsureNativeSeatInput {
        command_id: CommandId::new(),
        project,
        candidate: SeatId::new(),
        explicitly_selected: None,
    });

    assert!(matches!(
        result,
        Err(hull_store::StoreError::ProjectArchived)
    ));
    assert_eq!(
        store.seat_view_snapshot(project, 500).unwrap().seats.len(),
        0
    );
}
