use super::*;
use tempfile::TempDir;

fn route(name: &str) -> SeatModelRoute {
    SeatModelRoute::new(name).unwrap()
}

#[test]
fn route_identifier_rejects_empty_control_and_unbounded_values() {
    assert!(SeatModelRoute::new("  ").is_err());
    assert!(SeatModelRoute::new("route\nname").is_err());
    assert!(SeatModelRoute::new("x".repeat(129)).is_err());
}

#[test]
fn model_changes_reject_a_seat_outside_the_requested_scope() {
    let directory = TempDir::new().unwrap();
    let store = Store::open(directory.path().join("wrong-scope.sqlite3")).unwrap();
    let project = ProjectId::new();
    let other_project = ProjectId::new();
    let seat = SeatId::new();
    for (id, name) in [(project, "Source"), (other_project, "Other")] {
        store.create_project(id, name, directory.path()).unwrap();
    }
    store
        .create_seat(project, seat, "Worker", "worker")
        .unwrap();
    let target = route("selected");
    assert!(matches!(
        store.set_seat_model(other_project, seat, target.clone()),
        Err(StoreError::Team(crate::TeamErrorKind::SeatNotFound))
    ));
    assert!(matches!(
        store.set_seat_model(project, SeatId::new(), target),
        Err(StoreError::Team(crate::TeamErrorKind::SeatNotFound))
    ));
    assert_eq!(
        store.seat_model_selection(project, seat).unwrap().current,
        None
    );
}
