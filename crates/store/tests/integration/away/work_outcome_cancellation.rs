use super::create_project;
use hull_core::CreateWorkInput;
use hull_core::{Actor, AttemptId, RunId, RunTarget, SeatId, TaskId};
use hull_store::{NewRun, Store};
use tempfile::TempDir;

#[test]
fn declared_work_cancellation_is_durable_after_reopen() -> Result<(), Box<dyn std::error::Error>> {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("declared-cancellation.sqlite3");
    let store = Store::open(&database).unwrap();
    let project = create_project(&store, directory.path(), "Declared cancellation project");
    let owner = SeatId::new();
    let task = TaskId::new();
    store
        .create_seat(project, owner, "Worker", "worker")
        .unwrap();
    store
        .create_work(CreateWorkInput {
            task,
            scope: hull_core::Scope::new(project, None, None).unwrap(),
            title: "Work".to_owned(),
            outcome: "Complete the work".to_owned(),
            done_condition: "The work is no longer needed".to_owned(),
            owner,
            input: vec![hull_core::Message::new(
                hull_core::MessageId::new(),
                hull_core::Role::User,
                vec![hull_core::ContentBlock::Text {
                    text: "Do the requested work.".into(),
                }],
            )],
        })
        .unwrap();
    let run = RunId::new();
    store
        .begin_run(&NewRun {
            id: run,
            target: RunTarget::Project { project, task },
            seat: owner,
            route_id: "route".to_owned(),
            model: "model".to_owned(),
        })
        .unwrap();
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

    let reopened = Store::open(database).unwrap();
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
