use super::*;

#[test]
fn cancelling_a_running_run_ends_it_once() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let project = create_project(&store, directory.path());
    let owner = SeatId::new();
    let (_, _, new_run) = create_run(&store, project, owner);
    let run = new_run.id;
    store.begin_run(&new_run).unwrap();

    store
        .finish_run(run, hull_core::RunState::Cancelled, owner, None)
        .unwrap();
    let record = store.run_record(Some(project), run).unwrap().unwrap();
    assert_eq!(record.state, hull_core::RunState::Cancelled);
    assert!(matches!(
        store.finish_run(run, hull_core::RunState::Cancelled, owner, None),
        Err(StoreError::Run(hull_store::RunErrorKind::InvalidTransition))
    ));
    assert!(matches!(
        store.switch_route(
            run,
            "route",
            "model",
            &hull_core::Message::new(
                hull_core::MessageId::new(),
                hull_core::Role::Assistant,
                vec![]
            )
        ),
        Err(StoreError::Run(hull_store::RunErrorKind::InvalidTransition))
    ));
}

#[test]
fn away_briefing_bounds_run_activity_to_the_interval_after_reopen() {
    use hull_core::{
        Actor, AwayBriefingInput, AwayIntervalId, AwayPolicyRevision, BriefingKind, PresenceMode,
        RunState::Failed, SetPresenceInput,
    };
    let directory = TempDir::new().unwrap();
    let path = directory.path().join("activity.sqlite3");
    let store = Store::open(&path).unwrap();
    let project = create_project(&store, directory.path());
    let foreign_project = create_project(&store, directory.path());
    let owner = SeatId::new();
    let foreign_owner = SeatId::new();
    let (_, _, before) = create_run(&store, project, owner);
    store.begin_run(&before).unwrap();
    store.finish_run(before.id, Failed, owner, None).unwrap();
    let interval = AwayIntervalId::new();
    for (revision, mode) in [(1, PresenceMode::Away), (2, PresenceMode::Present)] {
        if mode == PresenceMode::Present {
            for (scope, seat) in [(project, owner), (foreign_project, foreign_owner)] {
                let (_, _, run) = create_run(&store, scope, seat);
                store.begin_run(&run).unwrap();
                store.finish_run(run.id, Failed, seat, None).unwrap();
            }
        }
        store
            .set_presence(SetPresenceInput {
                actor: Actor::User,
                expected_revision: AwayPolicyRevision::new(revision).unwrap(),
                mode,
                interval: Some(interval),
            })
            .unwrap();
    }
    let (_, _, after) = create_run(&store, project, owner);
    store.begin_run(&after).unwrap();
    store.finish_run(after.id, Failed, owner, None).unwrap();
    let input = AwayBriefingInput {
        interval,
        authorized_projects: vec![project],
        include_host: false,
    };
    let first = store.away_briefing(input.clone()).unwrap();
    let failures: Vec<_> = first
        .items
        .iter()
        .filter(|item| item.kind == BriefingKind::Failure)
        .collect();
    assert_eq!(failures.len(), 1);
    assert_ne!(failures[0].run, Some(before.id));
    assert_ne!(failures[0].run, Some(after.id));
    let source = failures[0].seat.as_ref().expect("recorded run owner");
    assert_eq!(source.id, owner);
    assert!(!source.assigned);
    drop(store);
    let reopened = Store::open(&path).unwrap();
    assert_eq!(reopened.away_briefing(input).unwrap(), first);
}

#[test]
fn only_the_run_owner_can_finish_it() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let project = create_project(&store, directory.path());
    let owner = SeatId::new();
    let (_, _, new_run) = create_run(&store, project, owner);
    let run = new_run.id;
    store.begin_run(&new_run).unwrap();
    assert!(matches!(
        store.finish_run(run, hull_core::RunState::Cancelled, SeatId::new(), None),
        Err(StoreError::Work(hull_store::WorkErrorKind::WrongOwner))
    ));
    assert!(matches!(
        store.finish_run(RunId::new(), hull_core::RunState::Cancelled, owner, None),
        Err(StoreError::Run(hull_store::RunErrorKind::NotFound))
    ));
}

#[test]
fn route_switch_cannot_restart_an_interrupted_run_while_its_seat_is_busy() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let project = create_project(&store, directory.path());
    let owner = SeatId::new();
    let (_, _, first) = create_run(&store, project, owner);
    let first_id = first.id;
    store.begin_run(&first).unwrap();
    store
        .finish_run(first_id, hull_core::RunState::Interrupted, owner, None)
        .unwrap();
    let (_, _, second) = create_run(&store, project, owner);
    store.begin_run(&second).unwrap();
    assert!(matches!(
        store.switch_route(
            first_id,
            "route",
            "model",
            &hull_core::Message::new(
                hull_core::MessageId::new(),
                hull_core::Role::Assistant,
                vec![]
            )
        ),
        Err(StoreError::Run(hull_store::RunErrorKind::InvalidTransition))
    ));
}
