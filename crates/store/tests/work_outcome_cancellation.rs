use super::{create_project, start_run};
use hull_core::{
    Actor, AttemptState, CommandId, ContentHash, EffectId, OwnerFence, ProjectId, RunId, RunState,
    SeatId, Timestamp, ToolCallId,
};
use hull_store::{Store, StoreError, WorkCancellationReplayInput};
use tempfile::TempDir;

#[test]
fn declared_work_outcome_allows_atomic_run_cancellation_after_source_closure() {
    check_completion_cancellation(false);
}

#[test]
fn rejected_completion_cancellation_preserves_unsettled_effect_after_reopen() {
    check_completion_cancellation(true);
}

fn check_completion_cancellation(reopen: bool) {
    let directory = TempDir::new().unwrap();
    let store = Store::open(directory.path().join("cancel-after-outcome.sqlite3")).unwrap();
    let project = create_project(&store, "Cancellation outcome project");
    let owner = SeatId::new();
    let (task, item, run, attempt, fence) = start_run(&store, project, owner);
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
            "Work completed before the run was cancelled".to_owned(),
            Vec::new(),
        )
        .unwrap();
    assert!(matches!(
        store.cancel_run_attempt(CommandId::new(), run, attempt, fence),
        Err(StoreError::InvalidTransition)
    ));
    if reopen {
        drop(store);
        check_completion_settlement_after_reopen(
            &directory.path().join("cancel-after-outcome.sqlite3"),
            project,
            run,
            effect,
            fence,
        );
        return;
    }
    store
        .settle_effect(
            CommandId::new(),
            effect,
            hull_core::ToolOutcome::Success { content: vec![] },
            fence.seat,
        )
        .unwrap();
    store
        .cancel_run_attempt(CommandId::new(), run, attempt, fence)
        .unwrap();
    let snapshot = store.work_snapshot(project, task, 10).unwrap();
    assert_eq!(
        snapshot.obligations[0].state,
        hull_store::QueueItemState::Completed
    );
    assert_eq!(
        snapshot
            .completion
            .as_ref()
            .map(|outcome| outcome.result.as_str()),
        Some("Work completed before the run was cancelled")
    );
    assert!(
        snapshot
            .obligations
            .iter()
            .all(|obligation| obligation.state != hull_store::QueueItemState::Pending)
    );
}

#[test]
fn cancellation_snapshot_reads_persisted_record_after_reopen() {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("cancellation-reader.sqlite3");
    let store = Store::open(&database).unwrap();
    let project = create_project(&store, "Cancellation reader project");
    let owner = SeatId::new();
    let (task, item, run, attempt, _fence) = start_run(&store, project, owner);
    let before = store.work_snapshot(project, task, 10).unwrap();
    drop(store);

    let reason = "Work is no longer needed";
    let declared_at = Timestamp::now();
    let connection = rusqlite::Connection::open(&database).unwrap();
    connection
        .execute(
            "INSERT INTO work_cancellations(task_id,source_item_id,source_run_id,source_attempt_id,revision,reason,actor_json,declared_at,evidence_json) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9)",
            rusqlite::params![
                task.to_string(),
                item.to_string(),
                run.to_string(),
                attempt.to_string(),
                i64::try_from(before.revision).unwrap(),
                reason,
                serde_json::to_string(&Actor::Seat(owner)).unwrap(),
                declared_at.as_utc().to_rfc3339(),
                "[]",
            ],
        )
        .unwrap();
    drop(connection);

    let reopened = Store::open(&database).unwrap();
    assert!(matches!(
        reopened.declare_work_completed(
            CommandId::new(),
            task,
            item,
            run,
            attempt,
            before.revision,
            owner,
            "Must not complete after cancellation".to_owned(),
            Vec::new(),
        ),
        Err(StoreError::WorkAlreadyCancelled)
    ));
    let after = reopened.work_snapshot(project, task, 10).unwrap();
    assert_eq!(after.obligations, before.obligations);
    let cancellation = after.cancellation.unwrap();
    assert_eq!(cancellation.revision, before.revision);
    assert_eq!(cancellation.reason, reason);
    assert_eq!(cancellation.actor, Actor::Seat(owner));
    assert_eq!(cancellation.declared_at, declared_at);
    assert_eq!(cancellation.source_item, item);
    assert_eq!(cancellation.source_run, run);
    assert_eq!(cancellation.source_attempt, attempt);
    assert!(cancellation.current);
}

#[test]
fn declared_work_cancellation_is_durable_and_exactly_replayable() {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("declared-cancellation.sqlite3");
    let store = Store::open(&database).unwrap();
    let project = create_project(&store, "Declared cancellation project");
    let owner = SeatId::new();
    let (task, item, run, attempt, _fence) = start_run(&store, project, owner);
    let before = store.work_snapshot(project, task, 10).unwrap();
    let command_id = CommandId::new();
    let reason = "Work is no longer needed";

    let receipt = store
        .declare_work_cancelled(
            command_id,
            task,
            item,
            run,
            attempt,
            before.revision,
            owner,
            reason.to_owned(),
            Vec::new(),
        )
        .unwrap();
    let after = store.work_snapshot(project, task, 10).unwrap();
    assert_eq!(after.revision, before.revision + 1);
    assert_eq!(
        after.obligations[0].state,
        hull_store::QueueItemState::Pending
    );
    let cancellation = after.cancellation.as_ref().unwrap();
    assert_eq!(cancellation.reason, reason);
    assert_eq!(cancellation.source_item, item);
    assert_eq!(cancellation.source_run, run);
    assert_eq!(cancellation.source_attempt, attempt);
    assert!(cancellation.current);
    let recovery = store.recovery_snapshot(project).unwrap();
    assert_eq!(recovery.runs[0].state, RunState::Running);
    assert_eq!(recovery.attempts[0].state, AttemptState::Running);

    drop(store);
    let reopened = Store::open(&database).unwrap();
    let reopened_snapshot = reopened.work_snapshot(project, task, 10).unwrap();
    let replay = |reason| {
        reopened.replay_work_cancellation(WorkCancellationReplayInput {
            command_id,
            scope: &reopened_snapshot.scope,
            task,
            run,
            attempt,
            owner,
            reason,
            evidence: &[],
        })
    };
    assert_eq!(
        replay(reason).unwrap(),
        Some(receipt.clone()),
        "reopen and the cancellation revision do not change exact replay"
    );
    assert!(matches!(
        replay("Different cancellation reason"),
        Err(StoreError::CommandPayloadConflict)
    ));
    assert_eq!(
        reopened
            .declare_work_cancelled(
                command_id,
                task,
                item,
                run,
                attempt,
                before.revision,
                owner,
                reason.to_owned(),
                Vec::new(),
            )
            .unwrap(),
        receipt
    );
}

fn check_completion_settlement_after_reopen(
    database: &std::path::Path,
    project: ProjectId,
    run: RunId,
    effect: EffectId,
    fence: OwnerFence,
) {
    let store = Store::open(database).unwrap();
    let snapshot = store.recovery_snapshot(project).unwrap();
    assert_eq!(snapshot.runs.len(), 1);
    assert_eq!(snapshot.runs[0].context.run, run);
    assert_eq!(snapshot.runs[0].state, RunState::Running);
    assert_eq!(snapshot.attempts.len(), 1);
    assert_eq!(snapshot.attempts[0].state, AttemptState::Running);
    assert_eq!(snapshot.effects.len(), 1);
    assert_eq!(snapshot.effects[0].effect, effect);
    assert_eq!(snapshot.effects[0].state, hull_store::EffectState::Unknown);
    store
        .settle_effect(
            CommandId::new(),
            effect,
            hull_core::ToolOutcome::Success { content: vec![] },
            fence.seat,
        )
        .unwrap();
    assert_eq!(store.recovery_snapshot(project).unwrap().effects.len(), 0);
}
