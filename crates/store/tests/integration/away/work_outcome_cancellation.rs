use super::{create_project, start_run};
use hull_core::{Actor, CommandId, ContentHash, EffectId, SeatId, ToolCallId};
use hull_store::{Store, StoreError};
use tempfile::TempDir;

#[test]
fn unsettled_completion_effect_survives_rejected_cancellation_and_reopen() {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("cancel-after-outcome.sqlite3");
    let store = Store::open(&database).unwrap();
    let project = create_project(&store, "Cancellation outcome project");
    let owner = SeatId::new();
    let (task, item, run, attempt, _) = start_run(&store, project, owner);
    let effect = EffectId::new();
    store
        .record_effect_intent(
            CommandId::new(),
            run,
            attempt,
            effect,
            ToolCallId::new(),
            "project.complete_work",
            ContentHash::sha256(b"completion arguments"),
            owner,
        )
        .unwrap();
    store
        .mark_effect_dispatched(CommandId::new(), effect, owner)
        .unwrap();
    store
        .declare_work_completed(
            CommandId::new(),
            task,
            item,
            run,
            attempt,
            1,
            owner,
            "Work completed".to_owned(),
            Vec::new(),
        )
        .unwrap();
    assert!(matches!(
        store.cancel_run_attempt(CommandId::new(), run, attempt, owner),
        Err(StoreError::InvalidTransition)
    ));
    drop(store);

    let reopened = Store::open(database).unwrap();
    let recovery = reopened.startup_snapshot(project, 100).unwrap();
    assert_eq!(recovery.unsettled_effects.len(), 1);
    assert_eq!(recovery.unsettled_effects[0].effect, effect);
    assert_eq!(
        recovery.unsettled_effects[0].state,
        hull_store::EffectState::Unknown
    );
    reopened
        .settle_effect(
            CommandId::new(),
            effect,
            hull_core::ToolOutcome::Success { content: vec![] },
            owner,
        )
        .unwrap();
    reopened
        .cancel_run_attempt(CommandId::new(), run, attempt, owner)
        .unwrap();
    assert_eq!(
        reopened
            .work_snapshot(project, task, 10)
            .unwrap()
            .completion
            .unwrap()
            .result,
        "Work completed"
    );
}

#[test]
fn declared_work_cancellation_is_durable_after_reopen() {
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
}
