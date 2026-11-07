use super::*;

fn assert_cancel_preconditions(
    store: &Store,
    run: RunId,
    attempt: hull_core::AttemptId,
    owner: SeatId,
) {
    assert!(matches!(
        store.transition_run(CommandId::new(), run, hull_core::RunState::Cancelled, owner,),
        Err(StoreError::InvalidTransition)
    ));
    assert!(matches!(
        store.cancel_run_attempt(CommandId::new(), run, hull_core::AttemptId::new(), owner,),
        Err(StoreError::AttemptNotFound)
    ));
    assert!(matches!(
        store.cancel_run_attempt(CommandId::new(), hull_core::RunId::new(), attempt, owner,),
        Err(StoreError::RunNotFound)
    ));
}

#[test]
fn cancelling_run_and_active_attempt_is_atomic() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let project = create_project(&store);
    let owner = SeatId::new();
    let (_, fence, context) = create_run(&store, project, owner);
    let run = context.run;
    let source_revision = context.sources[0].clone();
    store.begin_run(context).unwrap();

    let attempt = hull_core::AttemptId::new();
    store
        .start_attempt(
            run,
            attempt,
            hull_core::AttemptRouteSnapshot {
                provider: "test-provider".to_owned(),
                route: "test-route".to_owned(),
                model: "test-model".to_owned(),
                source_revision,
                credential_ref: None,
            },
            None,
        )
        .unwrap();

    assert_cancel_preconditions(&store, run, attempt, fence.seat);

    let cancel_command = CommandId::new();
    store
        .cancel_run_attempt(cancel_command, run, attempt, fence.seat)
        .unwrap();

    let cancelled_events = store
        .events_after(project, EventCursor::ZERO, 100)
        .unwrap()
        .events
        .into_iter()
        .filter(|event| event.correlation == cancel_command)
        .collect::<Vec<_>>();
    assert_eq!(cancelled_events.len(), 2);
    assert!(matches!(
        cancelled_events[0].event,
        hull_core::DomainEvent::RunTransitioned {
            run: event_run,
            state: hull_core::RunState::Cancelled,
        } if event_run == run
    ));
    assert!(matches!(
        cancelled_events[1].event,
        hull_core::DomainEvent::AttemptTransitioned {
            run: event_run,
            attempt: event_attempt,
            state: hull_core::AttemptState::Cancelled,
            failure_detail: None,
        } if event_run == run && event_attempt == attempt
    ));
    assert!(matches!(
        store.cancel_run_attempt(CommandId::new(), run, attempt, fence.seat),
        Err(StoreError::InvalidTransition)
    ));
}

#[test]
fn cancelling_without_an_active_attempt_prevents_a_later_attempt_start() {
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
    store.begin_run(context).unwrap();

    store
        .transition_run(
            CommandId::new(),
            run,
            hull_core::RunState::Cancelled,
            fence.seat,
        )
        .unwrap();
    assert!(matches!(
        store.start_attempt(run, hull_core::AttemptId::new(), route, None,),
        Err(StoreError::InvalidTransition)
    ));
}
