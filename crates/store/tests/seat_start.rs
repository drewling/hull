#![allow(dead_code, unused_imports)]
use hull_core::{
    CommandId, DeliveryPolicy, ProjectId, SeatId, SeatLifecycleState,
    ViewAvailability,
};
use hull_store::{EnsureNativeSeatInput, Store};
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












