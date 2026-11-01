#![allow(dead_code, unused_imports)]
use super::{create_project, start_run};
use hull_core::{
    AttemptState, CommandId, ContentHash, EffectId, OwnerFence, ProjectId, RunId, RunState, SeatId,
    ToolCallId,
};
use hull_store::{Store, StoreError};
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
    let (task, item, run, attempt, fence, operation) = start_run(&store, project, owner);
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
            fence,
            &operation.as_ref(),
        )
        .unwrap();
    store
        .mark_effect_dispatched(CommandId::new(), effect, fence, &operation.as_ref())
        .unwrap();
    store
        .declare_work_completed_with_permit(
            CommandId::new(),
            task,
            item,
            run,
            attempt,
            1,
            fence,
            "Work completed before the run was cancelled".to_owned(),
            Vec::new(),
            &operation.as_ref(),
        )
        .unwrap();
    assert!(matches!(
        store.cancel_run_attempt(CommandId::new(), run, attempt, fence, &operation.as_ref()),
        Err(StoreError::InvalidTransition)
    ));
    if reopen {
        drop(operation);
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
            fence,
        )
        .unwrap();
    store
        .cancel_run_attempt(CommandId::new(), run, attempt, fence, &operation.as_ref())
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
            fence,
        )
        .unwrap();
    assert_eq!(store.recovery_snapshot(project).unwrap().effects.len(), 0);
}
