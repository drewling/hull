use crate::{open_store, start_work, team};
use hull_core::{Actor, AttemptId};

#[test]
fn declared_work_cancellation_is_durable_after_reopen() -> Result<(), Box<dyn std::error::Error>> {
    let (directory, store, project, owner) = team();
    let (task, run) = start_work(&store, project, owner);
    let attempt = AttemptId::FIRST;
    let before = store.work_snapshot(project, task, 10).unwrap();
    assert!(matches!(
        store.declare_work_cancelled(
            task,
            run,
            attempt.next().unwrap(),
            owner,
            "Work is no longer needed".to_owned(),
            Vec::new(),
        ),
        Err(hull_store::StoreError::Work(
            hull_store::WorkErrorKind::WrongOwner
        ))
    ));
    assert_eq!(store.work_snapshot(project, task, 10).unwrap(), before);
    store
        .declare_work_cancelled(
            task,
            run,
            attempt,
            owner,
            "Work is no longer needed".to_owned(),
            Vec::new(),
        )
        .unwrap();
    let declared = store.work_snapshot(project, task, 10).unwrap();
    assert!(matches!(
        store.declare_work_cancelled(
            task,
            run,
            attempt,
            owner,
            "Work is no longer needed".to_owned(),
            Vec::new(),
        ),
        Err(hull_store::StoreError::Run(
            hull_store::RunErrorKind::InvalidTransition
        ))
    ));
    assert_eq!(store.work_snapshot(project, task, 10).unwrap(), declared);
    drop(store);

    let reopened = open_store(&directory);
    let cancellation = reopened
        .work_snapshot(project, task, 10)
        .unwrap()
        .cancellation
        .unwrap();
    assert_eq!(cancellation.reason, "Work is no longer needed");
    assert_eq!(cancellation.actor, Actor::Seat(owner));
    assert_eq!(cancellation.source_task, task);
    assert_eq!(cancellation.source_run, run);
    assert_eq!(cancellation.source_attempt, attempt);
    assert!(cancellation.current);
    let page = reopened
        .get_work_outcome_page_for_user(&[project], project, task, None)
        .unwrap()
        .unwrap();
    assert_eq!(page.kind, hull_core::WorkOutcomeKind::Cancellation);
    assert_eq!(page.source_task, task);
    assert_eq!(page.text, "Work is no longer needed");
    assert!(page.next_cursor.is_none());
    Ok(())
}
