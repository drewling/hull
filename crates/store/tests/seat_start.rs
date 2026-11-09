use hull_core::{
    CommandId, DeliveryPolicy, ProjectId, SeatId, SeatLifecycleState, ViewAvailability,
};
use hull_store::{EnsureNativeSeatInput, Store};
use tempfile::TempDir;

#[test]
fn empty_project_start_provisions_one_native_seat() {
    let directory = TempDir::new().unwrap();
    let store = Store::open(directory.path().join("hull.sqlite3")).unwrap();
    let project = ProjectId::new();
    store
        .create_project(CommandId::new(), project, "First project")
        .unwrap();
    let candidate = SeatId::new();
    let created = store
        .ensure_native_seat_for_start(EnsureNativeSeatInput {
            command_id: CommandId::new(),
            project,
            candidate,
            explicitly_selected: None,
        })
        .unwrap();
    assert_eq!(created.seat, candidate);
    assert!(created.created);
    let snapshot = store.seat_view_snapshot(project, 500).unwrap();
    assert_eq!(snapshot.availability, ViewAvailability::Available(()));
    assert_eq!(snapshot.seats.len(), 1);
    assert_eq!(snapshot.seats[0].seat, candidate);
    assert_eq!(snapshot.seats[0].display_name, "Builder");
    assert_eq!(
        snapshot.seats[0].delivery.desired_policy,
        ViewAvailability::Available(DeliveryPolicy::Automatic)
    );
    let lifecycle = store.startup_snapshot(project, 500).unwrap();
    assert_eq!(lifecycle.seats.len(), 1);
    assert_eq!(lifecycle.seats[0].seat, candidate);
    assert_eq!(lifecycle.seats[0].state, SeatLifecycleState::Awake);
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
