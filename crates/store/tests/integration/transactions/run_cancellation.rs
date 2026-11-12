use super::*;

#[test]
fn cancelling_a_running_run_ends_it_once() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let project = create_project(&store);
    let owner = SeatId::new();
    let (_, _, new_run) = create_run(&store, project, owner);
    let run = new_run.id;
    store.begin_run(&new_run).unwrap();

    let cancel_command = CommandId::new();
    store
        .finish_run(
            cancel_command,
            run,
            hull_core::RunState::Cancelled,
            owner,
            None,
        )
        .unwrap();

    let cancelled_events = store
        .events_after(project, EventCursor::ZERO, 100)
        .unwrap()
        .events
        .into_iter()
        .filter(|event| matches!(event.event, hull_core::DomainEvent::RunTransitioned { run: event_run, state: hull_core::RunState::Cancelled } if event_run == run))
        .collect::<Vec<_>>();
    assert_eq!(cancelled_events.len(), 1);
    assert!(matches!(
        cancelled_events[0].event,
        hull_core::DomainEvent::RunTransitioned {
            run: event_run,
            state: hull_core::RunState::Cancelled,
        } if event_run == run
    ));
    assert!(matches!(
        store.finish_run(
            CommandId::new(),
            run,
            hull_core::RunState::Cancelled,
            owner,
            None
        ),
        Err(StoreError::InvalidTransition)
    ));
    assert!(matches!(
        store.switch_route(
            run,
            "route",
            "model",
            hull_core::Message::new(
                hull_core::MessageId::new(),
                hull_core::Role::Assistant,
                vec![]
            )
        ),
        Err(StoreError::InvalidTransition)
    ));
}

#[test]
fn only_the_run_owner_can_finish_it() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let project = create_project(&store);
    let owner = SeatId::new();
    let (_, _, new_run) = create_run(&store, project, owner);
    let run = new_run.id;
    store.begin_run(&new_run).unwrap();
    assert!(matches!(
        store.finish_run(
            CommandId::new(),
            run,
            hull_core::RunState::Cancelled,
            SeatId::new(),
            None
        ),
        Err(StoreError::WrongOwner)
    ));
    assert!(matches!(
        store.finish_run(
            CommandId::new(),
            RunId::new(),
            hull_core::RunState::Cancelled,
            owner,
            None
        ),
        Err(StoreError::RunNotFound)
    ));
}

#[test]
fn route_switch_cannot_restart_an_interrupted_run_while_its_seat_is_busy() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let project = create_project(&store);
    let owner = SeatId::new();
    let (_, _, first) = create_run(&store, project, owner);
    let first_id = first.id;
    store.begin_run(&first).unwrap();
    store
        .finish_run(
            CommandId::new(),
            first_id,
            hull_core::RunState::Interrupted,
            owner,
            None,
        )
        .unwrap();
    let (_, _, second) = create_run(&store, project, owner);
    store.begin_run(&second).unwrap();
    assert!(matches!(
        store.switch_route(
            first_id,
            "route",
            "model",
            hull_core::Message::new(
                hull_core::MessageId::new(),
                hull_core::Role::Assistant,
                vec![]
            )
        ),
        Err(StoreError::InvalidTransition)
    ));
}
