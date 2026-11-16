use hull_core::{CommandId, ProjectId, SeatId};
use hull_store::{EnsureNativeSeatInput, Store};
use tempfile::TempDir;

#[test]
fn empty_project_start_provisions_one_native_seat() {
    let directory = TempDir::new().unwrap();
    let store = Store::open(directory.path().join("hull.sqlite3")).unwrap();
    let project = ProjectId::new();
    store
        .create_project(
            CommandId::new(),
            project,
            "First project",
            std::path::Path::new("/project"),
        )
        .unwrap();
    let candidate = SeatId::new();
    let seat = store
        .ensure_native_seat_for_start(EnsureNativeSeatInput {
            project,
            candidate,
            explicitly_selected: None,
            initial_model: None,
        })
        .unwrap();
    assert_eq!(seat, candidate);
    let snapshot = store.seat_view_snapshot(project, 500).unwrap();
    assert_eq!(snapshot.availability, Ok(()));
    assert_eq!(snapshot.seats.len(), 1);
    assert_eq!(snapshot.seats[0].seat, candidate);
    assert_eq!(snapshot.seats[0].display_name, "Builder");
}

#[test]
fn a_second_auto_start_reuses_the_idle_seat_and_keeps_its_model() {
    let directory = TempDir::new().unwrap();
    let store = Store::open(directory.path().join("hull.sqlite3")).unwrap();
    let project = ProjectId::new();
    store
        .create_project(
            CommandId::new(),
            project,
            "First project",
            std::path::Path::new("/project"),
        )
        .unwrap();
    let first_model = hull_core::SeatModelRoute::new("first-route").unwrap();
    let later_model = hull_core::SeatModelRoute::new("later-route").unwrap();
    let first = store
        .ensure_native_seat_for_start(EnsureNativeSeatInput {
            project,
            candidate: SeatId::new(),
            explicitly_selected: None,
            initial_model: Some(first_model.clone()),
        })
        .unwrap();
    let second = store
        .ensure_native_seat_for_start(EnsureNativeSeatInput {
            project,
            candidate: SeatId::new(),
            explicitly_selected: None,
            initial_model: Some(later_model),
        })
        .unwrap();
    assert_eq!(second, first);
    assert_eq!(
        store.seat_model_selection(project, first).unwrap().current,
        hull_core::SeatModelTarget::Explicit(first_model)
    );
    assert_eq!(
        store.seat_view_snapshot(project, 500).unwrap().seats.len(),
        1
    );
}

#[test]
fn native_seat_start_returns_the_explicitly_selected_seat() {
    let directory = TempDir::new().unwrap();
    let store = Store::open(directory.path().join("hull.sqlite3")).unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    store
        .create_project(
            CommandId::new(),
            project,
            "Ordinary seat",
            std::path::Path::new("/project"),
        )
        .unwrap();
    store
        .create_seat(CommandId::new(), project, seat, "Builder", "assistant")
        .unwrap();
    let started = store
        .ensure_native_seat_for_start(EnsureNativeSeatInput {
            project,
            candidate: SeatId::new(),
            explicitly_selected: Some(seat),
            initial_model: None,
        })
        .unwrap();
    assert_eq!(started, seat);
}
