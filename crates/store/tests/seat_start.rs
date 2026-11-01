use hull_core::{
    CommandId, ContentHash, DeliveryPolicy, ProjectId, ProjectRelativePath, QueueItemId,
    RunContext, RunId, Scope, SeatId, SeatLifecycleState, SourceRevision, TaskId, Timestamp,
    ViewAvailability,
};
use hull_store::{CreateWorkInput, EnsureNativeSeatInput, Store};
use tempfile::TempDir;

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
    let cursor = store.seat_view_snapshot(project, 500).unwrap().cursor;
    let input = EnsureNativeSeatInput {
        command_id: request,
        project,
        candidate,
        explicitly_selected: None,
        expected_cursor: cursor,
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
        .ensure_native_seat_for_start(EnsureNativeSeatInput {
            expected_cursor: snapshot.cursor,
            ..input
        })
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
            expected_cursor: store.seat_view_snapshot(project, 500).unwrap().cursor,
        })
        .unwrap();
    let snapshot = store.seat_view_snapshot(project, 500).unwrap();
    let second = store
        .ensure_native_seat_for_start(EnsureNativeSeatInput {
            command_id: CommandId::new(),
            project,
            candidate: SeatId::new(),
            explicitly_selected: None,
            expected_cursor: snapshot.cursor,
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
        expected_cursor: store.seat_view_snapshot(project, 500).unwrap().cursor,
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
            expected_cursor: store.seat_view_snapshot(first_project, 500).unwrap().cursor,
        })
        .unwrap();
    let second = store
        .ensure_native_seat_for_start(EnsureNativeSeatInput {
            command_id: CommandId::new(),
            project: second_project,
            candidate: second_candidate,
            explicitly_selected: None,
            expected_cursor: store
                .seat_view_snapshot(second_project, 500)
                .unwrap()
                .cursor,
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
fn automatic_start_skips_paused_seats_and_explicit_selection_rejects_them() {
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
    let cursor = store.seat_view_snapshot(project, 500).unwrap().cursor;

    let selected = store
        .ensure_native_seat_for_start(EnsureNativeSeatInput {
            command_id: CommandId::new(),
            project,
            candidate: SeatId::new(),
            explicitly_selected: None,
            expected_cursor: cursor,
        })
        .unwrap();
    assert_eq!(selected.seat, automatic);
    assert!(!selected.created);

    let explicit = store.ensure_native_seat_for_start(EnsureNativeSeatInput {
        command_id: CommandId::new(),
        project,
        candidate: SeatId::new(),
        explicitly_selected: Some(paused),
        expected_cursor: cursor,
    });
    assert!(matches!(
        explicit,
        Err(hull_store::StoreError::LifecycleBlocked)
    ));
}

#[test]
fn all_known_running_seats_allow_native_seat_provisioning() {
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
            owner: active_seat,
            source_revision: None,
        })
        .unwrap();
    let operation = store.begin_project_operation(project).unwrap();
    let operation_ref = operation.as_ref();
    let lease = store
        .acquire_owner(
            active_seat,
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

    let receipt = store
        .ensure_native_seat_for_start(EnsureNativeSeatInput {
            command_id: CommandId::new(),
            project,
            candidate: SeatId::new(),
            explicitly_selected: None,
            expected_cursor: store.seat_view_snapshot(project, 500).unwrap().cursor,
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
        expected_cursor: store.seat_view_snapshot(project, 500).unwrap().cursor,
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
