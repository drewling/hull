use crate::{open_store, seat, start_work, team};
use hull_core::{
    Actor, AwayBriefingInput, AwayIntervalId, AwayPolicyRevision, BriefingKind, PresenceMode,
    RunId, RunState, SetPresenceInput,
};
use hull_store::StoreError;

#[test]
fn cancelling_a_running_run_ends_it_once() {
    let (_directory, store, project, owner) = team();
    let (_, run) = start_work(&store, project, owner);

    assert!(matches!(
        store.finish_run(run, RunState::Cancelled, hull_core::SeatId::new(), None),
        Err(StoreError::Work(hull_store::WorkErrorKind::WrongOwner))
    ));
    assert!(matches!(
        store.finish_run(RunId::new(), RunState::Cancelled, owner, None),
        Err(StoreError::Run(hull_store::RunErrorKind::NotFound))
    ));
    store
        .finish_run(run, RunState::Cancelled, owner, None)
        .unwrap();
    let record = store.run_record(Some(project), run).unwrap().unwrap();
    assert_eq!(record.state, RunState::Cancelled);
    assert!(matches!(
        store.finish_run(run, RunState::Cancelled, owner, None),
        Err(StoreError::Run(hull_store::RunErrorKind::InvalidTransition))
    ));
}

#[test]
fn away_briefing_bounds_run_activity_to_the_interval_after_reopen() {
    let (directory, store, project, owner) = team();
    let foreign_project = crate::create_project(&store, directory.path());
    let foreign_owner = seat(&store, foreign_project, "Foreign");
    let fail = |project, owner| {
        let (_, run) = start_work(&store, project, owner);
        store
            .finish_run(run, RunState::Failed, owner, None)
            .unwrap();
        run
    };
    let before = fail(project, owner);
    let interval = AwayIntervalId::new();
    for (revision, mode) in [(1, PresenceMode::Away), (2, PresenceMode::Present)] {
        if mode == PresenceMode::Present {
            fail(project, owner);
            fail(foreign_project, foreign_owner);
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
    let after = fail(project, owner);
    let input = AwayBriefingInput {
        interval,
        authorized_projects: vec![project],
        include_host: false,
    };
    let first = store
        .away_briefing_page(hull_core::AwayBriefingPageInput {
            briefing: input.clone(),
            cursor: None,
        })
        .unwrap();
    let failures: Vec<_> = first
        .items
        .iter()
        .filter(|item| item.kind == BriefingKind::Failure)
        .collect();
    assert_eq!(failures.len(), 1);
    assert_ne!(failures[0].run, Some(before));
    assert_ne!(failures[0].run, Some(after));
    let source = failures[0].seat.as_ref().expect("recorded run owner");
    assert_eq!(source.id, owner);
    assert!(!source.assigned);
    drop(store);
    assert_eq!(
        open_store(&directory)
            .away_briefing_page(hull_core::AwayBriefingPageInput {
                briefing: input,
                cursor: None
            })
            .unwrap(),
        first
    );
}
