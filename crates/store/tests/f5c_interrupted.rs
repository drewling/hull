use hull_core::{
    AttemptId, AttemptRouteSnapshot, AttemptState, CommandId, ContentHash, EventCursor, OwnerFence,
    ProjectId, ProjectRelativePath, QueueItemId, RunContext, RunId, RunState, Scope, SeatId,
    SourceRevision, TaskId, Timestamp,
};
use hull_store::{Store, StoreError};
use tempfile::TempDir;

fn setup(store: &Store) -> (ProjectId, RunId, OwnerFence, AttemptRouteSnapshot) {
    let project = ProjectId::new();
    store
        .create_project(CommandId::new(), project, "F5c interrupted test")
        .unwrap();
    let seat = SeatId::new();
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
    let fence = store
        .acquire_owner(
            seat,
            "f5c-test",
            Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(5)),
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
    store.begin_run(CommandId::new(), context).unwrap();
    let route = AttemptRouteSnapshot {
        provider: "fixture".into(),
        route: "fixture-route".into(),
        model: "fixture-model".into(),
        source_revision,
        credential_ref: None,
    };
    (project, run, fence, route)
}

#[test]
#[allow(clippy::too_many_lines)]
fn interrupted_run_persists_and_only_explicit_new_attempt_restarts_it() {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("hull.sqlite3");
    let store = Store::open(&database).unwrap();
    let (project, run, fence, route) = setup(&store);
    let first_attempt = AttemptId::new();
    store
        .start_attempt(CommandId::new(), run, first_attempt, route.clone(), fence)
        .unwrap();
    drop(store);
    let connection = rusqlite::Connection::open(&database).unwrap();
    connection.pragma_update(None, "user_version", 8).unwrap();
    drop(connection);
    let store = Store::open(&database).unwrap();
    store
        .transition_attempt(
            CommandId::new(),
            run,
            first_attempt,
            AttemptState::Interrupted,
            fence,
        )
        .unwrap();

    let interrupted_command = CommandId::new();
    let interrupted_receipt = store
        .transition_run(interrupted_command, run, RunState::Interrupted, fence)
        .unwrap();
    assert_eq!(interrupted_receipt.command_id, interrupted_command);
    drop(store);

    let store = Store::open(&database).unwrap();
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
        store.transition_run(CommandId::new(), run, RunState::Running, fence),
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
        )
        .unwrap();
    assert_eq!(retry_receipt.command_id, retry_command);
    assert_eq!(
        store
            .start_attempt(retry_command, run, retry_attempt, retry_route, fence)
            .unwrap(),
        retry_receipt
    );
    assert_eq!(
        store
            .transition_run(interrupted_command, run, RunState::Interrupted, fence,)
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
fn unsettled_effect_keeps_interrupted_run_recovery_required_and_blocks_retry() {
    let directory = TempDir::new().unwrap();
    let store = Store::open(directory.path().join("hull.sqlite3")).unwrap();
    let (project, run, fence, route) = setup(&store);
    let attempt = AttemptId::new();
    store
        .start_attempt(CommandId::new(), run, attempt, route.clone(), fence)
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
        )
        .unwrap();
    store
        .transition_attempt(
            CommandId::new(),
            run,
            attempt,
            AttemptState::Interrupted,
            fence,
        )
        .unwrap();
    assert!(matches!(
        store.transition_run(CommandId::new(), run, RunState::Interrupted, fence),
        Err(StoreError::InvalidTransition)
    ));
    assert!(matches!(
        store.start_attempt(CommandId::new(), run, AttemptId::new(), route, fence),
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
