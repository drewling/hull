use hull_core::{
    AttemptId, AttemptRouteSnapshot, AttemptState, CommandId, ContentHash, EventCursor, OwnerFence,
    ProjectId, ProjectRelativePath, QueueItemId, RunContext, RunId, RunState, Scope, SeatId,
    SourceRevision, TaskId, Timestamp,
};
use hull_store::{ProjectOperationPermit, RecoveryStart, Store, StoreError};
use tempfile::TempDir;

fn setup(
    store: &Store,
) -> (
    ProjectId,
    RunId,
    OwnerFence,
    AttemptRouteSnapshot,
    ProjectOperationPermit,
) {
    let project = ProjectId::new();
    store
        .create_project(CommandId::new(), project, "Restart recovery project")
        .unwrap();
    let seat = SeatId::new();
    store
        .create_seat(CommandId::new(), project, seat, "Restart worker", "worker")
        .unwrap();
    let task = TaskId::new();
    store
        .create_task(
            CommandId::new(),
            project,
            task,
            "Crash recovery",
            QueueItemId::new(),
            seat,
        )
        .unwrap();
    let operation = store.begin_project_operation(project).unwrap();
    let fence = store
        .acquire_owner(
            seat,
            "restart-recovery-test",
            Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(5)),
            &operation.as_ref(),
        )
        .unwrap()
        .fence;
    let source_revision = SourceRevision::new(
        ProjectRelativePath::new("instructions.md").unwrap(),
        ContentHash::sha256(b"instructions"),
    );
    let context = RunContext::new(
        RunId::new(),
        task,
        Scope::new(project, None, None).unwrap(),
        fence,
        vec![source_revision.clone()],
    );
    let run = context.run;
    store
        .begin_run(CommandId::new(), context, &operation.as_ref())
        .unwrap();
    let route = AttemptRouteSnapshot {
        provider: "fixture".into(),
        route: "fixture-route".into(),
        model: "fixture-model".into(),
        source_revision,
        credential_ref: None,
    };
    (project, run, fence, route, operation)
}

#[test]
#[allow(
    clippy::too_many_lines,
    reason = "One restart scenario verifies interrupted-run persistence and explicit-only retry admission."
)]
fn interrupted_run_persists_and_only_explicit_new_attempt_restarts_it() {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("hull.sqlite3");
    let store = Store::open(&database).unwrap();
    let (project, run, fence, route, operation) = setup(&store);
    let first_attempt = AttemptId::new();
    store
        .start_attempt(
            CommandId::new(),
            run,
            first_attempt,
            route.clone(),
            fence,
            &operation.as_ref(),
        )
        .unwrap();
    store
        .transition_attempt(
            CommandId::new(),
            run,
            first_attempt,
            AttemptState::Interrupted,
            fence,
            &operation.as_ref(),
        )
        .unwrap();

    let interrupted_command = CommandId::new();
    let interrupted_receipt = store
        .transition_run(
            interrupted_command,
            run,
            RunState::Interrupted,
            fence,
            &operation.as_ref(),
        )
        .unwrap();
    assert_eq!(interrupted_receipt.command_id, interrupted_command);
    drop(operation);
    drop(store);

    let store = Store::open(&database).unwrap();
    let RecoveryStart::Lease(recovery) = store.begin_project_recovery(project).unwrap() else {
        panic!("reopened project requires startup recovery");
    };
    recovery.finish(&store).unwrap();
    let operation = store.begin_project_operation(project).unwrap();
    let snapshot = store.startup_snapshot(project, 100).unwrap();
    assert!(
        snapshot
            .runs
            .iter()
            .any(|record| record.context.run == run && record.state == RunState::Interrupted)
    );
    assert!(snapshot.attempts.iter().any(|record| {
        record.run == run
            && record.attempt == first_attempt
            && record.state == AttemptState::Interrupted
    }));
    assert!(
        store
            .recovery_snapshot(project)
            .unwrap()
            .runs
            .iter()
            .any(|record| record.context.run == run && record.state == RunState::Interrupted)
    );
    assert!(matches!(
        store.transition_run(
            CommandId::new(),
            run,
            RunState::Running,
            fence,
            &operation.as_ref(),
        ),
        Err(StoreError::InvalidTransition)
    ));

    let retry_attempt = AttemptId::new();
    let retry_command = CommandId::new();
    let retry_route = route.clone();
    let retry_receipt = store
        .start_attempt(
            retry_command,
            run,
            retry_attempt,
            retry_route.clone(),
            fence,
            &operation.as_ref(),
        )
        .unwrap();
    assert_eq!(retry_receipt.command_id, retry_command);
    assert_eq!(
        store
            .start_attempt(
                retry_command,
                run,
                retry_attempt,
                retry_route,
                fence,
                &operation.as_ref(),
            )
            .unwrap(),
        retry_receipt
    );
    assert_eq!(
        store
            .transition_run(
                interrupted_command,
                run,
                RunState::Interrupted,
                fence,
                &operation.as_ref(),
            )
            .unwrap(),
        interrupted_receipt
    );
    let events = store.events_after(project, EventCursor::ZERO, 100).unwrap();
    assert!(events.events.iter().any(|event| matches!(
        event.event,
        hull_core::DomainEvent::RunTransitioned { run: event_run, state: RunState::Interrupted }
            if event_run == run
    )));
    assert!(events.events.iter().any(|event| matches!(
        event.event,
        hull_core::DomainEvent::AttemptTransitioned {
            run: event_run,
            attempt: event_attempt,
            state: AttemptState::Interrupted,
        } if event_run == run && event_attempt == first_attempt
    )));
    assert!(events.events.iter().any(|event| matches!(
        event.event,
        hull_core::DomainEvent::RunTransitioned { run: event_run, state: RunState::Running }
            if event_run == run
    )));
    assert!(events.events.iter().any(|event| matches!(
        event.event,
        hull_core::DomainEvent::AttemptTransitioned {
            run: event_run,
            attempt: event_attempt,
            state: hull_core::AttemptState::Running,
        } if event_run == run && event_attempt == retry_attempt
    )));
    let resumed_run_position = events
        .events
        .iter()
        .position(|event| {
            matches!(
                event.event,
                hull_core::DomainEvent::RunTransitioned { run: event_run, state: RunState::Running }
                    if event_run == run
            )
        })
        .unwrap();
    let retry_attempt_position = events
        .events
        .iter()
        .position(|event| {
            matches!(
                event.event,
                hull_core::DomainEvent::AttemptTransitioned {
                    run: event_run,
                    attempt: event_attempt,
                    state: AttemptState::Running,
                } if event_run == run && event_attempt == retry_attempt
            )
        })
        .unwrap();
    assert!(resumed_run_position < retry_attempt_position);
    let active = store.startup_snapshot(project, 100).unwrap();
    assert!(
        active
            .runs
            .iter()
            .any(|record| record.context.run == run && record.state == RunState::Running)
    );
    assert!(active.attempts.iter().any(|record| record.run == run
        && record.attempt == first_attempt
        && record.state == AttemptState::Interrupted));
    assert!(active.attempts.iter().any(|record| record.run == run
        && record.attempt == retry_attempt
        && record.state == AttemptState::Running));
}

#[test]
fn interrupted_attempt_with_running_run_remains_recoverable_after_reopen() {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("hull.sqlite3");
    let store = Store::open(&database).unwrap();
    let (project, run, fence, route, operation) = setup(&store);
    let attempt = AttemptId::new();
    store
        .start_attempt(
            CommandId::new(),
            run,
            attempt,
            route,
            fence,
            &operation.as_ref(),
        )
        .unwrap();

    // Simulate a crash after the attempt transition commits but before the run transition.
    store
        .transition_attempt(
            CommandId::new(),
            run,
            attempt,
            AttemptState::Interrupted,
            fence,
            &operation.as_ref(),
        )
        .unwrap();
    drop(operation);
    drop(store);

    let store = Store::open(&database).unwrap();
    let snapshot = store.startup_snapshot(project, 100).unwrap();
    assert!(
        snapshot
            .runs
            .iter()
            .any(|record| { record.context.run == run && record.state == RunState::Running })
    );
    assert!(snapshot.attempts.iter().any(|record| {
        record.run == run && record.attempt == attempt && record.state == AttemptState::Interrupted
    }));
}

#[test]
#[allow(
    clippy::too_many_lines,
    reason = "This regression exercises one retry generation from lease replacement through terminal run persistence."
)]
fn retry_attempt_terminalizes_historical_run_under_replacement_generation() {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("hull.sqlite3");
    let store = Store::open(&database).unwrap();
    let (project, run, original_fence, route, operation) = setup(&store);
    let first_attempt = AttemptId::new();
    store
        .start_attempt(
            CommandId::new(),
            run,
            first_attempt,
            route.clone(),
            original_fence,
            &operation.as_ref(),
        )
        .unwrap();
    store
        .transition_attempt(
            CommandId::new(),
            run,
            first_attempt,
            AttemptState::Interrupted,
            original_fence,
            &operation.as_ref(),
        )
        .unwrap();
    store
        .transition_run(
            CommandId::new(),
            run,
            RunState::Interrupted,
            original_fence,
            &operation.as_ref(),
        )
        .unwrap();

    rusqlite::Connection::open(&database)
        .unwrap()
        .execute(
            "UPDATE owner_leases SET expires_at=?1 WHERE seat_id=?2",
            rusqlite::params![
                (chrono::Utc::now() - chrono::Duration::seconds(1)).to_rfc3339(),
                original_fence.seat.to_string()
            ],
        )
        .unwrap();
    let retry_fence = store
        .acquire_owner(
            original_fence.seat,
            "retry-owner",
            Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(5)),
            &operation.as_ref(),
        )
        .unwrap()
        .fence;
    assert!(retry_fence.generation > original_fence.generation);

    let retry_attempt = AttemptId::new();
    store
        .start_attempt(
            CommandId::new(),
            run,
            retry_attempt,
            route,
            retry_fence,
            &operation.as_ref(),
        )
        .unwrap();
    let retry_snapshot = store
        .generation_retry_snapshot(project, run, retry_attempt)
        .unwrap();
    let retry_context = retry_snapshot.run.unwrap().context;
    assert_eq!(retry_context.owner, original_fence);
    assert!(matches!(
        store.transition_attempt(
            CommandId::new(),
            run,
            retry_attempt,
            AttemptState::Completed,
            original_fence,
            &operation.as_ref(),
        ),
        Err(StoreError::StaleFence | StoreError::WrongOwner)
    ));

    store
        .transition_attempt(
            CommandId::new(),
            run,
            retry_attempt,
            AttemptState::Completed,
            retry_fence,
            &operation.as_ref(),
        )
        .unwrap();
    store
        .transition_run(
            CommandId::new(),
            run,
            RunState::Completed,
            retry_fence,
            &operation.as_ref(),
        )
        .unwrap();

    let connection = rusqlite::Connection::open(&database).unwrap();
    let (state, historical_owner, historical_generation, current_attempt): (
        String,
        String,
        i64,
        Option<String>,
    ) = connection
        .query_row(
            "SELECT state,owner_seat,owner_generation,current_attempt_id FROM runs WHERE id=?1",
            [run.to_string()],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .unwrap();
    assert_eq!(state, "completed");
    assert_eq!(historical_owner, original_fence.seat.to_string());
    assert_eq!(
        historical_generation,
        i64::try_from(original_fence.generation.get()).unwrap()
    );
    assert_eq!(current_attempt, None);
}

#[test]
#[allow(
    clippy::too_many_lines,
    reason = "This restart regression follows one retry attempt through a replacement recovery lease while preserving historical run provenance."
)]
fn interrupted_retry_recovers_with_replacement_generation_and_exact_attempt_pin() {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("hull.sqlite3");
    let store = Store::open(&database).unwrap();
    let (project, run, original_fence, route, operation) = setup(&store);
    let first_attempt = AttemptId::new();
    store
        .start_attempt(
            CommandId::new(),
            run,
            first_attempt,
            route.clone(),
            original_fence,
            &operation.as_ref(),
        )
        .unwrap();
    store
        .transition_attempt(
            CommandId::new(),
            run,
            first_attempt,
            AttemptState::Interrupted,
            original_fence,
            &operation.as_ref(),
        )
        .unwrap();
    store
        .transition_run(
            CommandId::new(),
            run,
            RunState::Interrupted,
            original_fence,
            &operation.as_ref(),
        )
        .unwrap();
    expire_owner_lease(&database, original_fence.seat);
    let retry_fence = store
        .acquire_owner(
            original_fence.seat,
            "retry-recovery-owner",
            Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(5)),
            &operation.as_ref(),
        )
        .unwrap()
        .fence;
    let retry_attempt = AttemptId::new();
    store
        .start_attempt(
            CommandId::new(),
            run,
            retry_attempt,
            route,
            retry_fence,
            &operation.as_ref(),
        )
        .unwrap();
    drop(operation);
    drop(store);

    expire_owner_lease(&database, original_fence.seat);
    let store = Store::open(&database).unwrap();
    let RecoveryStart::Lease(recovery) = store.begin_project_recovery(project).unwrap() else {
        panic!("running retry must require startup recovery");
    };
    let replacement_fence = store
        .acquire_owner_during_recovery(
            project,
            original_fence.seat,
            "replacement-recovery-owner",
            Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(5)),
            &recovery.as_ref(),
        )
        .unwrap()
        .fence;
    assert!(replacement_fence.generation > retry_fence.generation);
    store
        .transition_attempt_during_recovery(
            CommandId::new(),
            project,
            run,
            retry_attempt,
            AttemptState::Interrupted,
            replacement_fence,
            &recovery.as_ref(),
        )
        .unwrap();
    store
        .transition_run_during_recovery(
            CommandId::new(),
            project,
            run,
            RunState::Interrupted,
            replacement_fence,
            &recovery.as_ref(),
        )
        .unwrap();
    recovery.finish(&store).unwrap();

    let snapshot = store.startup_snapshot(project, 100).unwrap();
    let recovered = snapshot
        .runs
        .iter()
        .find(|record| record.context.run == run)
        .unwrap();
    assert_eq!(recovered.state, RunState::Interrupted);
    assert_eq!(recovered.context.owner, original_fence);
    assert!(snapshot.attempts.iter().any(|record| {
        record.run == run
            && record.attempt == retry_attempt
            && record.state == AttemptState::Interrupted
            && record.owner == retry_fence
    }));
}

fn expire_owner_lease(database: &std::path::Path, seat: SeatId) {
    rusqlite::Connection::open(database)
        .unwrap()
        .execute(
            "UPDATE owner_leases SET expires_at=?1 WHERE seat_id=?2",
            rusqlite::params![
                (chrono::Utc::now() - chrono::Duration::seconds(1)).to_rfc3339(),
                seat.to_string()
            ],
        )
        .unwrap();
}

#[test]
fn interrupted_run_cannot_start_without_an_interrupted_attempt() {
    let directory = TempDir::new().unwrap();
    let store = Store::open(directory.path().join("hull.sqlite3")).unwrap();
    let (_project, run, fence, route, operation) = setup(&store);
    store
        .transition_run(
            CommandId::new(),
            run,
            RunState::Interrupted,
            fence,
            &operation.as_ref(),
        )
        .unwrap();

    assert!(matches!(
        store.start_attempt(
            CommandId::new(),
            run,
            AttemptId::new(),
            route,
            fence,
            &operation.as_ref(),
        ),
        Err(StoreError::InvalidTransition)
    ));
}

#[test]
fn unsettled_effect_keeps_interrupted_run_recovery_required_and_blocks_retry() {
    let directory = TempDir::new().unwrap();
    let store = Store::open(directory.path().join("hull.sqlite3")).unwrap();
    let (project, run, fence, route, operation) = setup(&store);
    let attempt = AttemptId::new();
    store
        .start_attempt(
            CommandId::new(),
            run,
            attempt,
            route.clone(),
            fence,
            &operation.as_ref(),
        )
        .unwrap();
    let effect = hull_core::EffectId::new();
    store
        .record_effect_intent(
            CommandId::new(),
            run,
            attempt,
            effect,
            hull_core::ToolCallId::new(),
            "fixture_tool",
            ContentHash::sha256(b"arguments"),
            fence,
            &operation.as_ref(),
        )
        .unwrap();
    store
        .transition_attempt(
            CommandId::new(),
            run,
            attempt,
            AttemptState::Interrupted,
            fence,
            &operation.as_ref(),
        )
        .unwrap();
    assert!(matches!(
        store.transition_run(
            CommandId::new(),
            run,
            RunState::Interrupted,
            fence,
            &operation.as_ref(),
        ),
        Err(StoreError::InvalidTransition)
    ));
    assert!(matches!(
        store.start_attempt(
            CommandId::new(),
            run,
            AttemptId::new(),
            route,
            fence,
            &operation.as_ref(),
        ),
        Err(StoreError::InvalidTransition)
    ));
    let snapshot = store.recovery_snapshot(project).unwrap();
    assert!(
        snapshot
            .runs
            .iter()
            .any(|record| record.context.run == run && record.state == RunState::Running)
    );
    assert!(
        snapshot
            .effects
            .iter()
            .any(|record| record.effect == effect)
    );
}
