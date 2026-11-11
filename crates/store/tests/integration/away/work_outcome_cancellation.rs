use super::{create_project, start_run};
use hull_core::{Actor, CommandId, SeatId};
use hull_store::Store;
use tempfile::TempDir;

#[test]
fn declared_work_cancellation_is_durable_after_reopen() -> Result<(), Box<dyn std::error::Error>> {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("declared-cancellation.sqlite3");
    let store = Store::open(&database).unwrap();
    let project = create_project(&store, "Declared cancellation project");
    let owner = SeatId::new();
    let (task, item, run, attempt, _) = start_run(&store, project, owner);
    let revision = store.work_snapshot(project, task, 10).unwrap().revision;
    store
        .declare_work_cancelled(
            CommandId::new(),
            task,
            item,
            run,
            attempt,
            revision,
            owner,
            "Work is no longer needed".to_owned(),
            Vec::new(),
        )
        .unwrap();
    drop(store);

    let reopened = Store::open(database).unwrap();
    let cancellation = reopened
        .work_snapshot(project, task, 10)
        .unwrap()
        .cancellation
        .unwrap();
    assert_eq!(cancellation.reason, "Work is no longer needed");
    assert_eq!(cancellation.actor, Actor::Seat(owner));
    assert_eq!(cancellation.source_item, item);
    assert_eq!(cancellation.source_run, run);
    assert_eq!(cancellation.source_attempt, attempt);
    assert!(cancellation.current);
    Ok(())
}
