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
        store.request_seat_model_change(other_project, seat, 0, target.clone()),
        Err(StoreError::Team(crate::TeamErrorKind::SeatNotFound))
    ));
    assert!(matches!(
        store.fail_pending_seat_model_change(other_project, seat, 0),
        Err(StoreError::Team(crate::TeamErrorKind::SeatNotFound))
    ));
    assert!(matches!(
        store.request_seat_model_change(project, SeatId::new(), 0, target.clone()),
        Err(StoreError::Team(crate::TeamErrorKind::SeatNotFound))
    ));
    assert!(matches!(
        store.fail_pending_seat_model_change(project, SeatId::new(), 0),
        Err(StoreError::Team(crate::TeamErrorKind::SeatNotFound))
    ));
    let current = store.seat_model_selection(project, seat).unwrap();
    assert_eq!(current.revision, 0);
    assert_eq!(current.current, None);
    assert_eq!(current.pending, None);
}

#[test]
fn repeating_current_idle_selection_is_applied_and_persists() {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("hull.sqlite3");
    let project = ProjectId::new();
    let seat = SeatId::new();
    let target = route("fast");
    let store = Store::open(&database).unwrap();
    store
        .create_project(project, "Selection test", std::path::Path::new("/project"))
        .unwrap();
    store
        .create_seat(project, seat, "Worker", "worker")
        .unwrap();
    let initial = store.seat_model_selection(project, seat).unwrap();
    assert_eq!(initial.revision, 0);
    assert_eq!(initial.current, None);
    assert_eq!(initial.pending, None);
    let initial_json: Option<String> = store
        .with_connection(|connection| {
            connection
                .query_row(
                    "SELECT model_route_current_json FROM seats WHERE id=?1",
                    [seat.to_string()],
                    |row| row.get(0),
                )
                .map_err(StoreError::from)
        })
        .unwrap();
    assert!(initial_json.is_none());

    let first = store
        .request_seat_model_change(project, seat, initial.revision, target.clone())
        .unwrap();
    assert_eq!(first.revision, 1);
    assert_eq!(first.current, Some(target.clone()));
    assert_eq!(first.pending, None);
    let saved_json: String = store
        .with_connection(|connection| {
            connection
                .query_row(
                    "SELECT model_route_current_json FROM seats WHERE id=?1",
                    [seat.to_string()],
                    |row| row.get(0),
                )
                .map_err(StoreError::from)
        })
        .unwrap();
    assert_eq!(saved_json, r#"{"route_id":"fast"}"#);
    let repeated = store
        .request_seat_model_change(project, seat, first.revision, target)
        .unwrap();
    assert_eq!(repeated.revision, 2);
    assert_eq!(repeated.current, first.current);
    assert_eq!(repeated.pending, None);
    drop(store);

    assert_eq!(
        Store::open(&database)
            .unwrap()
            .seat_model_selection(project, seat)
            .unwrap(),
        repeated
    );
}

#[test]
fn stored_model_outcomes_remain_readable_without_rewriting_them() {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("outcomes.sqlite3");
    let mut store = Store::open(&database).unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    store
        .create_project(project, "Model", directory.path())
        .unwrap();
    store
        .create_seat(project, seat, "Worker", "worker")
        .unwrap();
    let pending = route("pending");
    for outcome in ["applied", "pending", "superseded", "cleared", "failed"] {
        store
            .with_connection(|connection| {
                connection.execute(
                "UPDATE seats SET model_route_pending_json=?2,model_route_outcome=?3 WHERE id=?1",
                params![seat.to_string(), serde_json::to_string(&pending)?, outcome],
            )?;
                Ok(())
            })
            .unwrap();
        drop(store);
        store = Store::open(&database).unwrap();
        let selection = store.seat_model_selection(project, seat).unwrap();
        assert_eq!(selection.pending, Some(pending.clone()));
        assert_eq!(selection.pending_failed, outcome == "failed");
        let saved: String = store
            .with_connection(|connection| {
                Ok(connection.query_row(
                    "SELECT model_route_outcome FROM seats WHERE id=?1",
                    [seat.to_string()],
                    |row| row.get(0),
                )?)
            })
            .unwrap();
        assert_eq!(saved, outcome);
    }
    drop(store);
    let reopened = Store::open(&database).unwrap();
    let selection = reopened.seat_model_selection(project, seat).unwrap();
    assert_eq!(selection.pending, Some(pending));
    assert!(selection.pending_failed);
}

#[test]
fn stale_model_selection_revision_cannot_repeat_a_committed_change() {
    let directory = TempDir::new().unwrap();
    let store = Store::open(directory.path().join("stale-selection.sqlite3")).unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    store
        .create_project(project, "Model", directory.path())
        .unwrap();
    store
        .create_seat(project, seat, "Worker", "worker")
        .unwrap();
    let target = route("selected");
    let first = store
        .request_seat_model_change(project, seat, 0, target.clone())
        .unwrap();
    assert!(matches!(
        store.request_seat_model_change(project, seat, 0, target),
        Err(StoreError::Command(
            crate::CommandErrorKind::RevisionConflict
        ))
    ));
    assert_eq!(store.seat_model_selection(project, seat).unwrap(), first);
}

#[test]
fn selecting_current_route_clears_pending_route() {
    let directory = TempDir::new().unwrap();
    let store = Store::open(directory.path().join("clear-pending.sqlite3")).unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    store
        .create_project(
            project,
            "Clear pending model",
            std::path::Path::new("/project"),
        )
        .unwrap();
    store
        .create_seat(project, seat, "Worker", "worker")
        .unwrap();

    let current = route("current");
    let pending_target = route("pending");
    let selected = store
        .request_seat_model_change(project, seat, 0, current.clone())
        .unwrap();
    create_running_test_run(&store, project, seat);
    let pending = store
        .request_seat_model_change(project, seat, selected.revision, pending_target)
        .unwrap();

    let cleared = store
        .request_seat_model_change(project, seat, pending.revision, current.clone())
        .unwrap();
    assert_eq!(cleared.current, Some(current));
    assert_eq!(cleared.pending, None);
}

fn create_running_test_run(store: &Store, project: ProjectId, seat: SeatId) -> hull_core::RunId {
    let task = hull_core::TaskId::new();
    let run = hull_core::RunId::new();
    store
        .create_task(project, task, "Boundary route fixture", seat)
        .unwrap();
    store
        .with_connection(|connection| {
            connection.execute(
                "INSERT INTO runs(id,project_id,task_id,seat_id,state,route_id,model,started_at,source_task_id)
                 VALUES(?1,?2,?3,?4,'running','route','model','2026-01-01T00:00:00Z',?5)",
                params![
                    run.to_string(),
                    project.to_string(),
                    task.to_string(),
                    seat.to_string(),
                    task.to_string(),
                ],
            )?;
            Ok(())
        })
        .unwrap();
    run
}

#[test]
fn terminal_run_keeps_pending_route_for_validated_admission() {
    let directory = TempDir::new().unwrap();
    let store = Store::open(directory.path().join("release-pending.sqlite3")).unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    store
        .create_project(
            project,
            "Release pending route",
            std::path::Path::new("/project"),
        )
        .unwrap();
    store
        .create_seat(project, seat, "Worker", "worker")
        .unwrap();
    let current_target = route("valid");
    let pending_target = route("unavailable");
    store
        .request_seat_model_change(project, seat, 0, current_target.clone())
        .unwrap();
    assert_eq!(
        store
            .fail_pending_seat_model_change(project, seat, 1)
            .unwrap(),
        None
    );
    assert_eq!(
        store.seat_model_selection(project, seat).unwrap().revision,
        1
    );
    let run = create_running_test_run(&store, project, seat);

    let pending = store
        .request_seat_model_change(project, seat, 1, pending_target)
        .unwrap();
    assert_eq!(
        store
            .fail_pending_seat_model_change(project, seat, pending.revision)
            .unwrap(),
        None
    );
    assert_eq!(store.seat_model_selection(project, seat).unwrap(), pending);
    let replacement = route("new-selection");
    let revised = store
        .request_seat_model_change(project, seat, pending.revision, replacement.clone())
        .unwrap();
    store
        .with_connection(|connection| {
            connection.execute(
                "UPDATE runs SET state='completed' WHERE id=?1",
                [run.to_string()],
            )?;
            Ok(())
        })
        .unwrap();
    assert_eq!(store.seat_model_selection(project, seat).unwrap(), revised);
    assert_eq!(
        store
            .fail_pending_seat_model_change(project, seat, pending.revision)
            .unwrap(),
        None
    );
    assert_eq!(store.seat_model_selection(project, seat).unwrap(), revised);
    let failed = store
        .fail_pending_seat_model_change(project, seat, revised.revision)
        .unwrap()
        .unwrap();
    assert_eq!(failed.revision, revised.revision + 1);
    assert_eq!(failed.current, Some(current_target));
    assert_eq!(failed.pending, Some(replacement));
    assert!(failed.pending_failed);
    drop(store);
    let reopened = Store::open(directory.path().join("release-pending.sqlite3")).unwrap();
    assert_eq!(
        reopened.seat_model_selection(project, seat).unwrap(),
        failed
    );
    assert_eq!(
        reopened
            .fail_pending_seat_model_change(project, seat, revised.revision)
            .unwrap(),
        None
    );
    assert_eq!(
        reopened
            .fail_pending_seat_model_change(project, seat, failed.revision)
            .unwrap(),
        None
    );
    assert_eq!(
        reopened.seat_model_selection(project, seat).unwrap(),
        failed
    );
}
