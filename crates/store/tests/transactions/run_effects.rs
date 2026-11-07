use super::*;

#[test]
fn cancelled_run_cannot_dispatch_an_admitted_effect() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let project = create_project(&store);
    let owner = SeatId::new();
    let (_, fence, context) = create_run(&store, project, owner);
    let run = context.run;
    let route = hull_core::AttemptRouteSnapshot {
        provider: "test-provider".to_owned(),
        route: "test-route".to_owned(),
        model: "test-model".to_owned(),
        source_revision: context.sources[0].clone(),
        credential_ref: None,
    };
    store.begin_run(CommandId::new(), context).unwrap();
    let attempt = hull_core::AttemptId::new();
    store
        .start_attempt(CommandId::new(), run, attempt, route, fence)
        .unwrap();
    let effect = hull_core::EffectId::new();
    store
        .record_effect_intent(
            CommandId::new(),
            run,
            attempt,
            effect,
            hull_core::ToolCallId::new(),
            "send_message",
            ContentHash::sha256(b"args"),
            fence,
        )
        .unwrap();
    store
        .cancel_run_attempt(CommandId::new(), run, attempt, fence)
        .unwrap();

    assert!(matches!(
        store.mark_effect_dispatched(CommandId::new(), effect, fence),
        Err(StoreError::InvalidTransition)
    ));
    let recovery = store.recovery_snapshot(project).unwrap();
    assert_eq!(recovery.runs.len(), 0);
    assert_eq!(recovery.effects.len(), 1);
    assert_eq!(recovery.effects[0].state, hull_store::EffectState::Intent);
}

#[test]
fn no_dispatch_exact_retry_after_attempt_completion_returns_original_receipt() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let project = create_project(&store);
    let owner = SeatId::new();
    let (_, fence, context) = create_run(&store, project, owner);
    let run = context.run;
    store.begin_run(CommandId::new(), context).unwrap();
    let attempt = AttemptId::new();
    let route = hull_core::AttemptRouteSnapshot {
        provider: "test-provider".to_owned(),
        route: "test-route".to_owned(),
        model: "test-model".to_owned(),
        source_revision: hull_core::SourceRevision::new(
            ProjectRelativePath::new("instructions.md").unwrap(),
            ContentHash::sha256(b"pinned instructions"),
        ),
        credential_ref: None,
    };
    store
        .start_attempt(CommandId::new(), run, attempt, route, fence)
        .unwrap();

    let call = ToolCallId::new();
    let input = |command_id| RecordToolCallNotDispatchedInput {
        command_id,
        run,
        attempt,
        call,
        category: ToolActivityCategory::ProjectFile,
        outcome: ToolCallNoDispatchOutcome::Denied,
        fence,
    };
    let command_id = CommandId::new();
    let first = store
        .record_tool_call_not_dispatched(input(command_id))
        .unwrap();
    let replay = store
        .record_tool_call_not_dispatched(input(CommandId::new()))
        .unwrap();
    assert_eq!(first.first_cursor, replay.first_cursor);
    assert_eq!(first.last_cursor, replay.last_cursor);
    assert!(matches!(
        store.record_tool_call_not_dispatched(RecordToolCallNotDispatchedInput {
            outcome: ToolCallNoDispatchOutcome::Error,
            ..input(CommandId::new())
        },),
        Err(StoreError::ToolActivityConflict)
    ));

    assert!(matches!(
        store.record_effect_intent(
            CommandId::new(),
            run,
            attempt,
            EffectId::new(),
            call,
            "project.write_file",
            ContentHash::sha256(b"arguments"),
            fence,
        ),
        Err(StoreError::InvalidTransition)
    ));

    store
        .transition_attempt(
            CommandId::new(),
            run,
            attempt,
            hull_core::AttemptState::Failed,
            fence,
        )
        .unwrap();
    let completed_attempt_retry = store
        .record_tool_call_not_dispatched(input(command_id))
        .expect("an exact retry must return its receipt after the attempt completes");
    assert_eq!(completed_attempt_retry, first);

    drop(store);
    let store = open_store(&directory);
    let events = store.events_after(project, EventCursor::ZERO, 100).unwrap();
    let no_dispatch_events: Vec<_> = events
        .events
        .iter()
        .filter(|event| {
            matches!(
                event.event,
                hull_core::DomainEvent::ToolCallNotDispatched { call: event_call, .. }
                    if event_call == call
            )
        })
        .collect();
    assert_eq!(no_dispatch_events.len(), 1);
}

#[test]
fn no_dispatch_requires_the_attempt_owner_seat() {
    let directory = TempDir::new().unwrap();
    let database_path = directory.path().join("hull.sqlite3");
    let store = Store::open(&database_path).unwrap();
    let project = create_project(&store);
    let owner = SeatId::new();
    let (_, fence, context) = create_run(&store, project, owner);
    let run = context.run;
    store.begin_run(CommandId::new(), context).unwrap();
    let attempt = AttemptId::new();
    let route = hull_core::AttemptRouteSnapshot {
        provider: "test-provider".to_owned(),
        route: "test-route".to_owned(),
        model: "test-model".to_owned(),
        source_revision: hull_core::SourceRevision::new(
            ProjectRelativePath::new("instructions.md").unwrap(),
            ContentHash::sha256(b"pinned instructions"),
        ),
        credential_ref: None,
    };
    store
        .start_attempt(CommandId::new(), run, attempt, route, fence)
        .unwrap();

    let record = |call| RecordToolCallNotDispatchedInput {
        command_id: CommandId::new(),
        run,
        attempt,
        call,
        category: ToolActivityCategory::ProjectFile,
        outcome: ToolCallNoDispatchOutcome::Denied,
        fence,
    };
    store
        .record_tool_call_not_dispatched(record(ToolCallId::new()))
        .expect("the current attempt owner should be accepted");

    let other_seat = SeatId::new();
    let connection = rusqlite::Connection::open(&database_path).unwrap();
    connection
        .execute(
            "UPDATE attempts SET owner_seat=?1 WHERE run_id=?2 AND attempt_id=?3",
            rusqlite::params![other_seat.to_string(), run.to_string(), attempt.to_string()],
        )
        .unwrap();
    drop(connection);

    assert!(matches!(
        store.record_tool_call_not_dispatched(record(ToolCallId::new())),
        Err(StoreError::InvalidTransition)
    ));
}

#[test]
fn cancelled_no_dispatch_can_be_recorded_after_run_cancellation_only_without_effect() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let project = create_project(&store);
    let owner = SeatId::new();
    let (_, fence, context) = create_run(&store, project, owner);
    let run = context.run;
    store.begin_run(CommandId::new(), context).unwrap();
    let attempt = AttemptId::new();
    let route = hull_core::AttemptRouteSnapshot {
        provider: "test-provider".to_owned(),
        route: "test-route".to_owned(),
        model: "test-model".to_owned(),
        source_revision: hull_core::SourceRevision::new(
            ProjectRelativePath::new("instructions.md").unwrap(),
            ContentHash::sha256(b"pinned instructions"),
        ),
        credential_ref: None,
    };
    store
        .start_attempt(CommandId::new(), run, attempt, route, fence)
        .unwrap();

    let cancelled_call = ToolCallId::new();
    let effect_call = ToolCallId::new();
    store
        .record_effect_intent(
            CommandId::new(),
            run,
            attempt,
            EffectId::new(),
            effect_call,
            "project.write_file",
            ContentHash::sha256(b"effect call"),
            fence,
        )
        .unwrap();
    store
        .cancel_run_attempt(CommandId::new(), run, attempt, fence)
        .unwrap();

    let cancelled_input = |call| RecordToolCallNotDispatchedInput {
        command_id: CommandId::new(),
        run,
        attempt,
        call,
        category: ToolActivityCategory::ProjectFile,
        outcome: ToolCallNoDispatchOutcome::Cancelled,
        fence,
    };
    store
        .record_tool_call_not_dispatched(cancelled_input(cancelled_call))
        .expect("a cancellation-only result without an effect should survive run cancellation");
    assert!(matches!(
        store.record_tool_call_not_dispatched(cancelled_input(effect_call)),
        Err(StoreError::InvalidTransition)
    ));
    assert!(matches!(
        store.record_tool_call_not_dispatched(RecordToolCallNotDispatchedInput {
            outcome: ToolCallNoDispatchOutcome::Denied,
            ..cancelled_input(ToolCallId::new())
        }),
        Err(StoreError::InvalidTransition)
    ));
}
