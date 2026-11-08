use super::*;
use tempfile::TempDir;

fn route(name: &str) -> SeatModelRoute {
    let source = hull_core::SourceRevision::new(
        hull_core::ProjectRelativePath::new("hull-cli/provider-routes.json").unwrap(),
        hull_core::ContentHash::sha256(b"routes configuration v1"),
    );
    SeatModelRoute::new(name, source).unwrap()
}

#[test]
fn route_identifier_rejects_empty_control_and_unbounded_values() {
    let source = hull_core::SourceRevision::new(
        hull_core::ProjectRelativePath::new("hull-cli/provider-routes.json").unwrap(),
        hull_core::ContentHash::sha256(b"routes"),
    );
    assert!(SeatModelRoute::new("  ", source.clone()).is_err());
    assert!(SeatModelRoute::new("route\nname", source.clone()).is_err());
    assert!(SeatModelRoute::new("x".repeat(129), source).is_err());
}

#[test]
fn repeating_current_idle_selection_is_applied_and_persists() {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("hull.sqlite3");
    let project = ProjectId::new();
    let seat = SeatId::new();
    let command = CommandId::new();
    let target = route("fast");
    let store = Store::open(&database).unwrap();
    store
        .create_project(CommandId::new(), project, "Selection test")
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
            command,
            project,
            seat,
            initial.revision,
            SeatModelTarget::Explicit(target.clone()),
        )
        .unwrap();
    assert_eq!(first.revision, 1);
    assert_eq!(first.current, SeatModelTarget::Explicit(target.clone()));
    assert_eq!(first.pending, None);
    assert_eq!(first.outcome, Some(SeatModelSelectionOutcome::Applied));

    let repeated = store
        .request_seat_model_change(
            CommandId::new(),
            project,
            seat,
            first.revision,
            SeatModelTarget::Explicit(target),
        )
        .unwrap();
    assert_eq!(repeated.revision, 2);
    assert_eq!(repeated.current, first.current);
    assert_eq!(repeated.pending, None);
    assert_eq!(repeated.outcome, Some(SeatModelSelectionOutcome::Applied));
    drop(store);

    let reopened = Store::open(&database).unwrap();
    assert_eq!(
        reopened.seat_model_selection(project, seat).unwrap(),
        repeated
    );
}

#[test]
fn selecting_current_route_clears_pending_route() {
    let directory = TempDir::new().unwrap();
    let store = Store::open(directory.path().join("clear-pending.sqlite3")).unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    store
        .create_project(CommandId::new(), project, "Clear pending model")
        .unwrap();
    store
        .create_seat(CommandId::new(), project, seat, "Worker", "worker")
        .unwrap();

    let current = SeatModelTarget::Explicit(route("current"));
    let pending_target = SeatModelTarget::Explicit(route("pending"));
    let selected = store
        .request_seat_model_change(CommandId::new(), project, seat, 0, current.clone())
        .unwrap();
    create_running_test_run(&store, project, seat);
    let pending = store
        .request_seat_model_change(
            CommandId::new(),
            project,
            seat,
            selected.revision,
            pending_target,
        )
        .unwrap();

    let cleared = store
        .request_seat_model_change(
            CommandId::new(),
            project,
            seat,
            pending.revision,
            current.clone(),
        )
        .unwrap();
    assert_eq!(cleared.current, current);
    assert_eq!(cleared.pending, None);
    assert_eq!(cleared.outcome, Some(SeatModelSelectionOutcome::Cleared));
}

#[test]
fn pending_reset_to_host_default_is_applied_by_fresh_admission() {
    let directory = TempDir::new().unwrap();
    let store = Store::open(directory.path().join("pending-reset.sqlite3")).unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    store
        .create_project(CommandId::new(), project, "Pending reset")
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
                project,
                seat,
                1,
                selected,
                Some(SeatModelTarget::HostDefault),
                SeatModelSelectionOutcome::Pending,
                CommandId::new(),
                Actor::System,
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
            apply_pending_for_admission(
                &transaction,
                project,
                seat,
                &SeatModelAdmission {
                    expected_revision: pending.revision,
                    route: route("default"),
                    target: SeatModelTarget::HostDefault,
                    apply_pending: true,
                },
                CommandId::new(),
            )?;
            transaction.commit()?;
            Ok(())
        })
        .unwrap();

    let applied = store.seat_model_selection(project, seat).unwrap();
    assert_eq!(applied.revision, pending.revision + 1);
    assert_eq!(applied.current, SeatModelTarget::HostDefault);
    assert_eq!(applied.pending, None);
    assert_eq!(applied.outcome, Some(SeatModelSelectionOutcome::Applied));
}

fn create_running_test_run(store: &Store, project: ProjectId, seat: SeatId) -> hull_core::RunId {
    let task = hull_core::TaskId::new();
    let queue_item = hull_core::QueueItemId::new();
    let run = hull_core::RunId::new();
    store
        .create_task(
            CommandId::new(),
            project,
            task,
            "Boundary route fixture",
            queue_item,
            seat,
        )
        .unwrap();
    store
        .with_connection(|connection| {
            connection.execute(
                "INSERT INTO runs(id,project_id,task_id,context_json,state,owner_seat,source_queue_item_id,human_control_revision)
                 VALUES(?1,?2,?3,'{}','running',?4,?5,0)",
                params![
                    run.to_string(),
                    project.to_string(),
                    task.to_string(),
                    seat.to_string(),
                    queue_item.to_string(),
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
        .create_project(CommandId::new(), project, "Release pending route")
        .unwrap();
    store
        .create_seat(CommandId::new(), project, seat, "Worker", "worker")
        .unwrap();
    let current_target = SeatModelTarget::Explicit(route("valid"));
    let pending_target = SeatModelTarget::Explicit(route("unavailable"));
    store
        .request_seat_model_change(CommandId::new(), project, seat, 0, current_target.clone())
        .unwrap();
    let run = create_running_test_run(&store, project, seat);

    let pending = store
        .request_seat_model_change(CommandId::new(), project, seat, 1, pending_target.clone())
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
    assert_eq!(store.seat_model_selection(project, seat).unwrap(), pending);
    let failed = store
        .fail_pending_seat_model_change(
            CommandId::new(),
            project,
            seat,
            pending.revision,
            &pending_target,
        )
        .unwrap()
        .unwrap();
    assert_eq!(failed.current, current_target);
    assert_eq!(failed.pending, Some(pending_target));
    assert_eq!(failed.outcome, Some(SeatModelSelectionOutcome::Failed));
}

fn pending_failure_fixture(
    directory: &TempDir,
) -> (Store, ProjectId, SeatId, SeatModelTarget, SeatModelTarget) {
    let database = directory.path().join("pending-failure.sqlite3");
    let store = Store::open(&database).unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    let current_target = SeatModelTarget::Explicit(route("current"));
    let pending_target = SeatModelTarget::Explicit(route("removed"));
    store
        .create_project(CommandId::new(), project, "Pending failure")
        .unwrap();
    store
        .create_seat(CommandId::new(), project, seat, "Worker", "worker")
        .unwrap();
    store
        .with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            persist_selection(
                &transaction,
                project,
                seat,
                4,
                current_target.clone(),
                Some(pending_target.clone()),
                SeatModelSelectionOutcome::Pending,
                CommandId::new(),
                Actor::System,
            )?;
            transaction.commit()?;
            Ok(())
        })
        .unwrap();
    (store, project, seat, current_target, pending_target)
}

fn fail_pending(
    store: &Store,
    project: ProjectId,
    seat: SeatId,
    expected_revision: u64,
    pending_target: &SeatModelTarget,
    command_id: CommandId,
) -> Option<SeatModelSelection> {
    store
        .fail_pending_seat_model_change(
            command_id,
            project,
            seat,
            expected_revision,
            pending_target,
        )
        .unwrap()
}

#[test]
fn unavailable_pending_route_persists_failed_outcome() {
    let directory = TempDir::new().unwrap();
    let (store, project, seat, current_target, pending_target) =
        pending_failure_fixture(&directory);
    let failure_command = CommandId::new();
    let failed = fail_pending(&store, project, seat, 4, &pending_target, failure_command).unwrap();
    assert_eq!(failed.revision, 5);
    assert_eq!(failed.current, current_target);
    assert_eq!(failed.pending, Some(pending_target.clone()));
    assert_eq!(failed.outcome, Some(SeatModelSelectionOutcome::Failed));
    drop(store);
    let reopened = Store::open(directory.path().join("pending-failure.sqlite3")).unwrap();
    assert_eq!(
        reopened.seat_model_selection(project, seat).unwrap(),
        failed
    );
    assert_eq!(
        fail_pending(
            &reopened,
            project,
            seat,
            4,
            &pending_target,
            CommandId::new()
        ),
        None
    );
}

#[test]
fn failed_pending_route_cannot_be_applied_during_admission() {
    let directory = TempDir::new().unwrap();
    let (store, project, seat, _, pending_target) = pending_failure_fixture(&directory);
    let failed = fail_pending(&store, project, seat, 4, &pending_target, CommandId::new()).unwrap();
    let pending_admission = SeatModelAdmission {
        expected_revision: failed.revision,
        route: route("removed"),
        target: pending_target.clone(),
        apply_pending: true,
    };
    let admission_result = store
        .with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let result = apply_pending_for_admission(
                &transaction,
                project,
                seat,
                &pending_admission,
                CommandId::new(),
            );
            transaction.commit()?;
            Ok(result)
        })
        .unwrap();
    assert!(matches!(
        admission_result,
        Err(StoreError::RevisionConflict)
    ));
}

#[test]
fn stale_failure_cannot_overwrite_a_newer_pending_selection() {
    let directory = TempDir::new().unwrap();
    let (store, project, seat, _, pending_target) = pending_failure_fixture(&directory);
    let failed = fail_pending(&store, project, seat, 4, &pending_target, CommandId::new()).unwrap();
    let newer_target = SeatModelTarget::Explicit(route("newer"));
    store
        .with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            persist_selection(
                &transaction,
                project,
                seat,
                6,
                failed.current.clone(),
                Some(newer_target.clone()),
                SeatModelSelectionOutcome::Pending,
                CommandId::new(),
                Actor::System,
            )?;
            transaction.commit()?;
            Ok(())
        })
        .unwrap();
    let newer = store.seat_model_selection(project, seat).unwrap();
    let stale = fail_pending(&store, project, seat, 4, &pending_target, CommandId::new());
    assert_eq!(stale, None);
    assert_eq!(store.seat_model_selection(project, seat).unwrap(), newer);
}

#[test]
fn failed_pending_route_does_not_emit_a_second_failure_at_its_new_revision() {
    let directory = TempDir::new().unwrap();
    let (store, project, seat, _, pending_target) = pending_failure_fixture(&directory);
    let failed = fail_pending(&store, project, seat, 4, &pending_target, CommandId::new()).unwrap();
    let cursor = store.snapshot(project).unwrap().cursor;

    assert_eq!(
        fail_pending(
            &store,
            project,
            seat,
            failed.revision,
            &pending_target,
            CommandId::new(),
        ),
        None
    );
    assert_eq!(store.snapshot(project).unwrap().cursor, cursor);
    assert_eq!(store.seat_model_selection(project, seat).unwrap(), failed);
}
