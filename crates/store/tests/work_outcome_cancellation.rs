use super::{acquire_fence, create_project, create_seat, start_run};
use hull_core::{
    Actor, ArtifactRef, AttemptState, CommandId, ContentHash, EffectId, OwnerFence, ProjectId,
    ProjectRelativePath, RunId, RunState, Scope, SeatId, ToolCallId,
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

#[test]
#[allow(clippy::too_many_lines)]
fn cancellation_declaration_preserves_pending_work_and_unsettled_effects() {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("declared-work-cancellation.sqlite3");
    let store = Store::open(&database).unwrap();
    let project = create_project(&store, "Declared cancellation project");
    let owner = SeatId::new();
    let (task, item, run, attempt, fence, operation) = start_run(&store, project, owner);
    let before = store.work_snapshot(project, task, 10).unwrap();
    let effect = EffectId::new();
    store
        .record_effect_intent(
            CommandId::new(),
            run,
            attempt,
            effect,
            ToolCallId::new(),
            "project.write",
            ContentHash::sha256(b"unsettled effect arguments"),
            fence,
            &operation.as_ref(),
        )
        .unwrap();
    store
        .mark_effect_dispatched(CommandId::new(), effect, fence, &operation.as_ref())
        .unwrap();
    let effects_before = store.recovery_snapshot(project).unwrap().effects;

    let command_id = CommandId::new();
    let reason = "The requested scope is no longer needed";
    let receipt = store
        .declare_work_cancelled_with_permit(
            command_id,
            task,
            item,
            run,
            attempt,
            before.revision,
            fence,
            reason.to_owned(),
            Vec::new(),
            &operation.as_ref(),
        )
        .unwrap();
    assert_eq!(receipt.task, Some(task));
    assert_eq!(receipt.queue_item, Some(item));
    assert_eq!(receipt.first_cursor, receipt.last_cursor);

    let after = store.work_snapshot(project, task, 10).unwrap();
    assert_eq!(after.obligations, before.obligations);
    assert_eq!(
        after.obligations[0].state,
        hull_store::QueueItemState::Pending
    );
    let cancellation = after.cancellation.as_ref().unwrap();
    assert_eq!(cancellation.reason, reason);
    assert_eq!(cancellation.actor, Actor::Seat(owner));
    assert_eq!(cancellation.source_item, item);
    assert_eq!(cancellation.source_run, run);
    assert_eq!(cancellation.source_attempt, attempt);
    assert!(cancellation.current);
    assert!(after.completion.is_none());
    assert!(after.acceptance.is_none());

    let active_work = store.project_active_work(project).unwrap();
    let active_item = active_work
        .items
        .iter()
        .find(|item| item.task == task)
        .expect("cancelled work with a pending obligation should remain in Active work");
    assert_eq!(active_item.cancellation.as_ref(), Some(cancellation));
    assert_eq!(
        active_item.pending_obligations,
        hull_core::ViewAvailability::Available(hull_store::PendingWorkObligations {
            count: 1,
            owner_seat_ids: vec![owner],
        })
    );

    let evidence = ArtifactRef {
        path: ProjectRelativePath::new("evidence/not-attached.txt").unwrap(),
        content_hash: ContentHash::sha256(b"evidence"),
        media_type: Some("text/plain".to_owned()),
    };
    assert!(matches!(
        store.declare_work_completed_with_permit(
            CommandId::new(),
            task,
            item,
            run,
            attempt,
            after.revision,
            fence,
            "Must not complete after cancellation".to_owned(),
            Vec::new(),
            &operation.as_ref(),
        ),
        Err(StoreError::WorkAlreadyCancelled)
    ));
    assert!(matches!(
        store.complete_work_with_evidence(
            CommandId::new(),
            task,
            item,
            after.revision,
            fence,
            vec![evidence.clone()],
        ),
        Err(StoreError::WorkAlreadyCancelled)
    ));
    assert!(matches!(
        store.accept_work(
            CommandId::new(),
            task,
            Actor::User,
            after.revision,
            vec![evidence],
        ),
        Err(StoreError::WorkAlreadyCancelled)
    ));

    let scope = Scope::new(project, None, None).unwrap();
    assert_eq!(
        store
            .replay_work_cancellation(WorkCancellationReplayInput {
                command_id,
                scope: &scope,
                task,
                run,
                attempt,
                fence,
                reason,
                evidence: &[],
            })
            .unwrap(),
        Some(receipt.clone())
    );
    assert!(matches!(
        store.replay_work_cancellation(WorkCancellationReplayInput {
            command_id,
            scope: &scope,
            task,
            run,
            attempt,
            fence,
            reason: "changed reason",
            evidence: &[],
        }),
        Err(StoreError::CommandPayloadConflict)
    ));

    let recovery = store.recovery_snapshot(project).unwrap();
    assert_eq!(recovery.runs[0].state, RunState::Running);
    assert_eq!(recovery.attempts[0].state, AttemptState::Running);
    assert_eq!(recovery.effects, effects_before);
    assert_eq!(recovery.effects[0].effect, effect);
    assert_eq!(recovery.effects[0].state, hull_store::EffectState::Unknown);

    drop(operation);
    drop(store);
    let reopened = Store::open(&database).unwrap();
    let snapshot = reopened.work_snapshot(project, task, 10).unwrap();
    assert_eq!(snapshot.obligations, before.obligations);
    assert_eq!(snapshot.cancellation, after.cancellation);
    assert_eq!(
        reopened
            .replay_work_cancellation(WorkCancellationReplayInput {
                command_id,
                scope: &scope,
                task,
                run,
                attempt,
                fence,
                reason,
                evidence: &[],
            })
            .unwrap(),
        Some(receipt)
    );
    assert_eq!(
        reopened.recovery_snapshot(project).unwrap().effects[0].state,
        hull_store::EffectState::Unknown
    );
    reopened
        .settle_effect(
            CommandId::new(),
            effect,
            hull_core::ToolOutcome::Success { content: vec![] },
            fence,
        )
        .unwrap();
    assert_eq!(reopened.recovery_snapshot(project).unwrap().effects, vec![]);
}

#[test]
fn cancellation_remains_current_after_evidence_attachment_and_reopen() {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("cancellation-evidence.sqlite3");
    let store = Store::open(&database).unwrap();
    let project = create_project(&store, "Cancellation evidence project");
    let owner = SeatId::new();
    let (task, item, run, attempt, fence, operation) = start_run(&store, project, owner);
    let before = store.work_snapshot(project, task, 10).unwrap();
    store
        .declare_work_cancelled_with_permit(
            CommandId::new(),
            task,
            item,
            run,
            attempt,
            before.revision,
            fence,
            "Work is no longer needed".to_owned(),
            Vec::new(),
            &operation.as_ref(),
        )
        .unwrap();

    let declared = store.work_snapshot(project, task, 10).unwrap();
    let declaration = declared.cancellation.as_ref().unwrap().clone();
    assert!(declaration.current);
    let evidence = ArtifactRef {
        path: ProjectRelativePath::new("evidence/after-cancellation.txt").unwrap(),
        content_hash: ContentHash::sha256(b"evidence attached after cancellation"),
        media_type: Some("text/plain".to_owned()),
    };
    store
        .attach_work_evidence(
            CommandId::new(),
            task,
            item,
            declared.revision,
            fence,
            evidence,
        )
        .unwrap();

    let attached = store.work_snapshot(project, task, 10).unwrap();
    assert_eq!(attached.revision, declared.revision + 1);
    assert_eq!(attached.evidence.len(), 1);
    let cancellation = attached.cancellation.as_ref().unwrap();
    assert_eq!(cancellation.revision, declaration.revision);
    assert!(cancellation.current);

    drop(operation);
    drop(store);
    let reopened = Store::open(&database).unwrap();
    let persisted = reopened.work_snapshot(project, task, 10).unwrap();
    assert_eq!(persisted.revision, attached.revision);
    assert_eq!(persisted.cancellation, attached.cancellation);
    assert!(persisted.cancellation.as_ref().unwrap().current);
    assert_eq!(persisted.evidence.len(), 1);
}

#[test]
fn cancellation_declaration_rejects_a_foreign_owner_fence() {
    let directory = TempDir::new().unwrap();
    let store = Store::open(directory.path().join("foreign-owner.sqlite3")).unwrap();
    let project = create_project(&store, "Foreign owner project");
    let owner = SeatId::new();
    let (task, item, run, attempt, _, operation) = start_run(&store, project, owner);
    let foreign_owner = SeatId::new();
    create_seat(&store, project, foreign_owner);
    let foreign_fence = acquire_fence(&store, project, foreign_owner);

    assert!(matches!(
        store.declare_work_cancelled_with_permit(
            CommandId::new(),
            task,
            item,
            run,
            attempt,
            1,
            foreign_fence,
            "Not this seat's run".to_owned(),
            Vec::new(),
            &operation.as_ref(),
        ),
        Err(StoreError::WrongOwner)
    ));
    let snapshot = store.work_snapshot(project, task, 10).unwrap();
    assert!(snapshot.cancellation.is_none());
    assert_eq!(
        snapshot.obligations[0].state,
        hull_store::QueueItemState::Pending
    );
}

#[test]
fn schema_49_migration_adds_cancellation_storage_without_changing_work() {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("schema-49.sqlite3");
    let store = Store::open(&database).unwrap();
    let project = create_project(&store, "Migration project");
    let (task, _, _, _, _, operation) = start_run(&store, project, SeatId::new());
    let before = store.work_snapshot(project, task, 10).unwrap();
    drop(operation);
    drop(store);

    let connection = rusqlite::Connection::open(&database).unwrap();
    connection
        .execute_batch(
            "DROP INDEX IF EXISTS one_prepared_patch_mutation_round_per_project; ALTER TABLE project_mutation_snapshots DROP COLUMN patch_after_exists; ALTER TABLE project_mutation_rounds DROP COLUMN patch_member_count; ALTER TABLE project_mutation_rounds DROP COLUMN patch_state;
             DROP TABLE work_cancellations;
             ALTER TABLE wake_intents DROP COLUMN continuation_context;
             PRAGMA user_version=49;",
        )
        .unwrap();
    drop(connection);

    let migrated = Store::open(&database).unwrap();
    let after = migrated.work_snapshot(project, task, 10).unwrap();
    assert_eq!(after.obligations, before.obligations);
    assert!(after.cancellation.is_none());
    drop(migrated);

    let connection = rusqlite::Connection::open(&database).unwrap();
    let version: i64 = connection
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .unwrap();
    let has_table: bool = connection
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='work_cancellations')",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(version, hull_store::CURRENT_SCHEMA_VERSION);
    assert!(has_table);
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
