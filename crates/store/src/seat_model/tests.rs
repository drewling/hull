use super::*;
use hull_core::CommandId;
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
fn project_free_lead_model_is_pinned_and_persists_across_reopen() {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("hull.sqlite3");
    let store = Store::open(&database).unwrap();
    let seat = SeatId::HULL_LEAD;
    let pinned = store
        .pin_default_seat_model(None, seat, &route("first"))
        .unwrap();
    assert_eq!(pinned.project, None);
    assert_eq!(pinned.current, SeatModelTarget::Explicit(route("first")));
    let unchanged = store
        .pin_default_seat_model(None, seat, &route("new-default"))
        .unwrap();
    assert_eq!(unchanged, pinned);
    let selected = store
        .request_seat_model_change(
            None,
            seat,
            pinned.revision,
            SeatModelTarget::Explicit(route("chosen")),
        )
        .unwrap();
    assert!(matches!(
        store.seat_model_selection(ProjectId::new(), seat),
        Err(StoreError::SeatNotFound)
    ));
    drop(store);
    let reopened = Store::open(&database).unwrap();
    assert_eq!(reopened.seat_model_selection(None, seat).unwrap(), selected);
}

#[test]
fn model_changes_reject_a_seat_outside_the_requested_scope() {
    let directory = TempDir::new().unwrap();
    let store = Store::open(directory.path().join("wrong-scope.sqlite3")).unwrap();
    let project = ProjectId::new();
    let other_project = ProjectId::new();
    let seat = SeatId::new();
    for (id, name) in [(project, "Source"), (other_project, "Other")] {
        store
            .create_project(CommandId::new(), id, name, directory.path())
            .unwrap();
    }
    store
        .create_seat(CommandId::new(), project, seat, "Worker", "worker")
        .unwrap();
    let target = SeatModelTarget::Explicit(route("selected"));
    assert!(matches!(
        store.request_seat_model_change(other_project, seat, 0, target.clone()),
        Err(StoreError::SeatNotFound)
    ));
    assert!(matches!(
        store.fail_pending_seat_model_change(other_project, seat, 0, &target),
        Err(StoreError::SeatNotFound)
    ));
    assert!(matches!(
        store.request_seat_model_change(project, SeatId::new(), 0, target.clone()),
        Err(StoreError::SeatNotFound)
    ));
    assert!(matches!(
        store.fail_pending_seat_model_change(project, SeatId::new(), 0, &target),
        Err(StoreError::SeatNotFound)
    ));
    let current = store.seat_model_selection(project, seat).unwrap();
    assert_eq!(current.revision, 0);
    assert_eq!(current.current, SeatModelTarget::HostDefault);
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
        .create_project(
            CommandId::new(),
            project,
            "Selection test",
            std::path::Path::new("/project"),
        )
        .unwrap();
    store
        .create_seat(CommandId::new(), project, seat, "Worker", "worker")
        .unwrap();
    let initial = store.seat_model_selection(project, seat).unwrap();
    assert_eq!(initial.revision, 0);
    assert_eq!(initial.current, SeatModelTarget::HostDefault);
    assert_eq!(initial.pending, None);

    let first = store
        .request_seat_model_change(
            project,
            seat,
            initial.revision,
            SeatModelTarget::Explicit(target.clone()),
        )
        .unwrap();
    assert_eq!(first.revision, 1);
    assert_eq!(first.current, SeatModelTarget::Explicit(target.clone()));
    assert_eq!(first.pending, None);
    let repeated = store
        .request_seat_model_change(
            project,
            seat,
            first.revision,
            SeatModelTarget::Explicit(target),
        )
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
        .create_project(CommandId::new(), project, "Model", directory.path())
        .unwrap();
    store
        .create_seat(CommandId::new(), project, seat, "Worker", "worker")
        .unwrap();
    let pending = SeatModelTarget::Explicit(route("pending"));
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
        .create_project(CommandId::new(), project, "Model", directory.path())
        .unwrap();
    store
        .create_seat(CommandId::new(), project, seat, "Worker", "worker")
        .unwrap();
    let target = SeatModelTarget::Explicit(route("selected"));
    let first = store
        .request_seat_model_change(project, seat, 0, target.clone())
        .unwrap();
    assert!(matches!(
        store.request_seat_model_change(project, seat, 0, target),
        Err(StoreError::RevisionConflict)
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
            CommandId::new(),
            project,
            "Clear pending model",
            std::path::Path::new("/project"),
        )
        .unwrap();
    store
        .create_seat(CommandId::new(), project, seat, "Worker", "worker")
        .unwrap();

    let current = SeatModelTarget::Explicit(route("current"));
    let pending_target = SeatModelTarget::Explicit(route("pending"));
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
    assert_eq!(cleared.current, current);
    assert_eq!(cleared.pending, None);
}

#[test]
fn pending_reset_to_host_default_is_applied_by_fresh_admission() {
    let directory = TempDir::new().unwrap();
    let store = Store::open(directory.path().join("pending-reset.sqlite3")).unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    store
        .create_project(
            CommandId::new(),
            project,
            "Pending reset",
            std::path::Path::new("/project"),
        )
        .unwrap();
    store
        .create_seat(CommandId::new(), project, seat, "Worker", "worker")
        .unwrap();

    let selected = SeatModelTarget::Explicit(route("fast"));
    store
        .with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            persist_selection(
                &transaction,
                Some(project),
                seat,
                1,
                &selected,
                Some(&SeatModelTarget::HostDefault),
                false,
            )?;
            transaction.commit()?;
            Ok(())
        })
        .unwrap();

    let pending = store.seat_model_selection(project, seat).unwrap();
    assert_eq!(pending.current, SeatModelTarget::Explicit(route("fast")));
    assert_eq!(pending.pending, Some(SeatModelTarget::HostDefault));

    store
        .with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            validate_and_apply_admission(
                &transaction,
                Some(project),
                seat,
                &SeatModelAdmission {
                    expected_revision: pending.revision,
                    route: route("default"),
                    target: SeatModelTarget::HostDefault,
                    apply_pending: true,
                },
            )?;
            transaction.commit()?;
            Ok(())
        })
        .unwrap();

    let applied = store.seat_model_selection(project, seat).unwrap();
    assert_eq!(applied.revision, pending.revision + 1);
    assert_eq!(applied.current, SeatModelTarget::HostDefault);
    assert_eq!(applied.pending, None);
}

#[test]
fn pinning_reopened_host_default_current_route_is_durable() {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("host-default-current.sqlite3");
    let project = ProjectId::new();
    let seat = SeatId::new();
    let store = Store::open(&database).unwrap();
    store
        .create_project(
            CommandId::new(),
            project,
            "Host default current",
            directory.path(),
        )
        .unwrap();
    store
        .create_seat(CommandId::new(), project, seat, "Worker", "worker")
        .unwrap();
    let host_default = store
        .request_seat_model_change(project, seat, 0, SeatModelTarget::HostDefault)
        .unwrap();
    drop(store);

    let store = Store::open(&database).unwrap();
    assert_eq!(
        store.seat_model_selection(project, seat).unwrap(),
        host_default
    );
    let pinned = store
        .pin_default_seat_model(project, seat, &route("first"))
        .unwrap();
    assert_eq!(pinned.current, SeatModelTarget::Explicit(route("first")));
    drop(store);

    assert_eq!(
        Store::open(&database)
            .unwrap()
            .seat_model_selection(project, seat)
            .unwrap(),
        pinned
    );
}

#[test]
fn pinning_reopened_host_default_pending_route_preserves_current() {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("host-default-pending.sqlite3");
    let project = ProjectId::new();
    let seat = SeatId::new();
    let store = Store::open(&database).unwrap();
    store
        .create_project(
            CommandId::new(),
            project,
            "Host default pending",
            directory.path(),
        )
        .unwrap();
    store
        .create_seat(CommandId::new(), project, seat, "Worker", "worker")
        .unwrap();
    let current = store
        .request_seat_model_change(project, seat, 0, SeatModelTarget::Explicit(route("first")))
        .unwrap();
    create_running_test_run(&store, project, seat);
    let host_default_pending = store
        .request_seat_model_change(
            project,
            seat,
            current.revision,
            SeatModelTarget::HostDefault,
        )
        .unwrap();
    drop(store);

    let store = Store::open(&database).unwrap();
    assert_eq!(
        store.seat_model_selection(project, seat).unwrap(),
        host_default_pending
    );
    let pinned = store
        .pin_default_seat_model(project, seat, &route("second"))
        .unwrap();
    assert_eq!(pinned.current, SeatModelTarget::Explicit(route("first")));
    assert_eq!(
        pinned.pending,
        Some(SeatModelTarget::Explicit(route("second")))
    );
    drop(store);

    assert_eq!(
        Store::open(&database)
            .unwrap()
            .seat_model_selection(project, seat)
            .unwrap(),
        pinned
    );
}

fn create_running_test_run(store: &Store, project: ProjectId, seat: SeatId) -> hull_core::RunId {
    let task = hull_core::TaskId::new();
    let run = hull_core::RunId::new();
    store
        .create_task(
            CommandId::new(),
            project,
            task,
            "Boundary route fixture",
            seat,
        )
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
            CommandId::new(),
            project,
            "Release pending route",
            std::path::Path::new("/project"),
        )
        .unwrap();
    store
        .create_seat(CommandId::new(), project, seat, "Worker", "worker")
        .unwrap();
    let current_target = SeatModelTarget::Explicit(route("valid"));
    let pending_target = SeatModelTarget::Explicit(route("unavailable"));
    store
        .request_seat_model_change(project, seat, 0, current_target.clone())
        .unwrap();
    let run = create_running_test_run(&store, project, seat);

    let pending = store
        .request_seat_model_change(project, seat, 1, pending_target.clone())
        .unwrap();
    assert_eq!(
        store
            .fail_pending_seat_model_change(project, seat, pending.revision, &pending_target)
            .unwrap(),
        None
    );
    assert_eq!(store.seat_model_selection(project, seat).unwrap(), pending);
    store
        .with_connection(|connection| {
            connection.execute(
                "UPDATE runs SET state='completed' WHERE id=?1",
                [run.to_string()],
            )?;
            Ok(())
        })
        .unwrap();
    assert_eq!(store.seat_model_selection(project, seat).unwrap(), pending);
    assert_eq!(
        store
            .fail_pending_seat_model_change(project, seat, pending.revision, &current_target)
            .unwrap(),
        None
    );
    assert_eq!(store.seat_model_selection(project, seat).unwrap(), pending);
    let failed = store
        .fail_pending_seat_model_change(project, seat, pending.revision, &pending_target)
        .unwrap()
        .unwrap();
    assert_eq!(failed.revision, pending.revision + 1);
    assert_eq!(failed.current, current_target);
    assert_eq!(failed.pending, Some(pending_target.clone()));
    assert!(failed.pending_failed);
    drop(store);
    let reopened = Store::open(directory.path().join("release-pending.sqlite3")).unwrap();
    assert_eq!(
        reopened.seat_model_selection(project, seat).unwrap(),
        failed
    );
    assert_eq!(
        reopened
            .fail_pending_seat_model_change(project, seat, pending.revision, &pending_target)
            .unwrap(),
        None
    );
}
