use super::{InvalidateContextCheckpointInput, Store, StoreError};
use hull_core::{
    Actor, AggregateId, ArtifactRef, AttemptId, AttemptRouteSnapshot, CheckpointInvalidationReason,
    CommandId, ContentHash, DomainEvent, EventCursor, MessageId, OwnerFence, ProjectId,
    ProjectRelativePath, QueueItemId, RunContext, RunId, Scope, SeatId, SourceRevision, TaskId,
    Timestamp,
};
use tempfile::TempDir;

struct RunningRun {
    _directory: TempDir,
    store: Store,
    project: ProjectId,
    seat: SeatId,
    run: RunId,
    attempt: AttemptId,
    fence: OwnerFence,
}

fn running_run() -> RunningRun {
    let directory = TempDir::new().unwrap();
    let store = Store::open(directory.path().join("hull.sqlite3")).unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    store
        .create_project(CommandId::new(), project, "Checkpoint admission")
        .unwrap();
    store
        .create_seat(CommandId::new(), project, seat, "Checkpoint seat", "worker")
        .unwrap();
    store
        .create_task(
            CommandId::new(),
            project,
            task,
            "Checkpoint admission",
            QueueItemId::new(),
            seat,
        )
        .unwrap();
    let fence = store
        .acquire_owner(
            project,
            seat,
            "checkpoint-admission-test",
            Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(5)),
        )
        .unwrap()
        .fence;
    let source_revision = SourceRevision::new(
        ProjectRelativePath::new("instructions.md").unwrap(),
        ContentHash::sha256(b"instructions"),
    );
    let run = RunId::new();
    store
        .begin_run(
            CommandId::new(),
            RunContext::new(
                run,
                task,
                Scope::new(project, None, None).unwrap(),
                fence,
                vec![source_revision.clone()],
            ),
        )
        .unwrap();
    let attempt = AttemptId::new();
    store
        .start_attempt(
            CommandId::new(),
            run,
            attempt,
            AttemptRouteSnapshot {
                provider: "fixture".into(),
                route: "fixture-route".into(),
                model: "fixture-model".into(),
                source_revision,
                credential_ref: None,
            },
            fence,
        )
        .unwrap();
    RunningRun {
        _directory: directory,
        store,
        project,
        seat,
        run,
        attempt,
        fence,
    }
}

fn invalidate_checkpoint(
    running: &RunningRun,
    input: &InvalidateContextCheckpointInput,
) -> Result<super::ContextCheckpointInvalidationReceipt, StoreError> {
    running.store.invalidate_context_checkpoint(input)
}

fn invalidation_input(
    running: &RunningRun,
    expected_revision: u64,
    expected_valid_tip: Option<ContentHash>,
    observed_revision: u64,
    observed_hash: ContentHash,
    command_id: CommandId,
) -> InvalidateContextCheckpointInput {
    InvalidateContextCheckpointInput {
        command_id,
        project: running.project,
        seat: running.seat,
        authority_run: running.run,
        authority_attempt: running.attempt,
        owner: running.fence,
        expected_revision,
        expected_valid_tip,
        observed_revision,
        observed_hash,
        reason: CheckpointInvalidationReason::ContentMismatch,
        now: Timestamp::from_utc(chrono::Utc::now()),
    }
}

// Rows admitted by an older Runtime remain readable and invalidatable. Seed that persisted
// shape directly because the automatic writer no longer has a production caller.
fn seed_legacy_checkpoint(
    running: &RunningRun,
    revision: u64,
    checkpoint_hash: ContentHash,
    parent_hash: Option<ContentHash>,
) -> super::ContextCheckpointAdmission {
    let snapshot = running
        .store
        .context_transcripts_with_snapshot(running.run)
        .unwrap()
        .1;
    let covered_through = MessageId::new();
    let source_prefix_hash = ContentHash::sha256(b"legacy source prefix");
    let connection = running.store.inner.connection.lock().unwrap();
    connection
        .execute(
            "INSERT INTO context_compaction_checkpoints(
                 project_id,seat_id,revision,checkpoint_hash,parent_hash,
                 authority_run,authority_attempt,source_run,source_attempt,
                 source_high_water,source_transcript_fingerprint,
                 covered_message_count,covered_through,source_prefix_hash,
                 owner_generation,format_version,summary_version
             ) VALUES(?1,?2,?3,?4,?5,?6,?7,?6,?7,?8,?9,1,?10,?11,?12,1,1)",
            rusqlite::params![
                running.project.to_string(),
                running.seat.to_string(),
                i64::try_from(revision).unwrap(),
                checkpoint_hash.to_string(),
                parent_hash.as_ref().map(ToString::to_string),
                running.run.to_string(),
                running.attempt.to_string(),
                snapshot.high_water.map(i64::try_from).transpose().unwrap(),
                snapshot.fingerprint.to_string(),
                covered_through.to_string(),
                source_prefix_hash.to_string(),
                i64::try_from(running.fence.generation.get()).unwrap(),
            ],
        )
        .unwrap();
    super::ContextCheckpointAdmission {
        project: running.project,
        seat: running.seat,
        revision,
        checkpoint_hash,
        parent_hash,
        authority_run: running.run,
        authority_attempt: running.attempt,
        source_run: running.run,
        source_attempt: running.attempt,
        source_high_water: snapshot.high_water,
        source_transcript_fingerprint: snapshot.fingerprint,
        covered_message_count: 1,
        covered_through: Some(covered_through),
        source_prefix_hash,
        owner_generation: running.fence.generation,
        format_version: 1,
        summary_version: 1,
    }
}

#[test]
fn invalidation_is_row_local_and_replays_its_event_receipt_once() {
    let running = running_run();
    let first = seed_legacy_checkpoint(&running, 1, ContentHash::sha256(b"first summary"), None);
    let second = seed_legacy_checkpoint(
        &running,
        2,
        ContentHash::sha256(b"second summary"),
        Some(first.checkpoint_hash.clone()),
    );
    let command_id = CommandId::new();
    let input = invalidation_input(
        &running,
        second.revision,
        Some(second.checkpoint_hash.clone()),
        first.revision,
        first.checkpoint_hash.clone(),
        command_id,
    );
    let receipt = invalidate_checkpoint(&running, &input).unwrap();

    assert_eq!(receipt.invalidated_revisions, vec![1]);
    assert_eq!(
        running
            .store
            .context_checkpoint_admissions(running.project, running.seat)
            .unwrap(),
        vec![second.clone()]
    );
    assert_eq!(
        running
            .store
            .context_checkpoint_revision(running.project, running.seat)
            .unwrap(),
        2,
        "invalidation must not reuse historical revisions"
    );
    let events = running
        .store
        .events_after(running.project, EventCursor::new(0), 10_000)
        .unwrap();
    let matches: Vec<_> = events
        .events
        .iter()
        .filter(|event| {
            matches!(
                &event.event,
                DomainEvent::ContextCheckpointInvalidated { .. }
            )
        })
        .collect();
    assert_eq!(matches.len(), 1);
    assert_eq!(matches[0].aggregate, AggregateId::Seat(running.seat));
    assert_eq!(matches[0].actor, Actor::System);
    assert_eq!(matches[0].scope.project(), Some(running.project));
    assert!(matches!(
        &matches[0].event,
        DomainEvent::ContextCheckpointInvalidated {
            revision: 1,
            reason: CheckpointInvalidationReason::ContentMismatch
        }
    ));
    assert_eq!(
        invalidate_checkpoint(&running, &input).unwrap(),
        receipt,
        "retrying the same command returns its original receipt"
    );
    let events_after_replay = running
        .store
        .events_after(running.project, EventCursor::new(0), 10_000)
        .unwrap();
    assert_eq!(
        events_after_replay
            .events
            .iter()
            .filter(|event| matches!(
                &event.event,
                DomainEvent::ContextCheckpointInvalidated { .. }
            ))
            .count(),
        1,
        "receipt replay must not append a second event"
    );
}

#[test]
fn invalidation_rejects_stale_tip_and_preserves_historical_revision() {
    let running = running_run();
    let first = seed_legacy_checkpoint(&running, 1, ContentHash::sha256(b"first summary"), None);
    let mut stale = invalidation_input(
        &running,
        1,
        None,
        first.revision,
        first.checkpoint_hash.clone(),
        CommandId::new(),
    );
    assert!(matches!(
        invalidate_checkpoint(&running, &stale),
        Err(StoreError::RevisionConflict)
    ));

    stale.expected_valid_tip = Some(first.checkpoint_hash.clone());
    invalidate_checkpoint(&running, &stale).unwrap();
    let duplicate = invalidation_input(
        &running,
        1,
        None,
        first.revision,
        first.checkpoint_hash.clone(),
        CommandId::new(),
    );
    assert!(matches!(
        invalidate_checkpoint(&running, &duplicate),
        Err(StoreError::RevisionConflict)
    ));
    let events = running
        .store
        .events_after(running.project, EventCursor::new(0), 10_000)
        .unwrap();
    assert_eq!(
        events
            .events
            .iter()
            .filter(|event| matches!(
                &event.event,
                DomainEvent::ContextCheckpointInvalidated { .. }
            ))
            .count(),
        1,
        "a fresh command cannot emit a second event for an invalidated root"
    );
    assert_eq!(
        running
            .store
            .context_checkpoint_admissions(running.project, running.seat)
            .unwrap(),
        Vec::new()
    );
    assert_eq!(
        running
            .store
            .context_checkpoint_revision(running.project, running.seat)
            .unwrap(),
        1,
        "invalidation must preserve the historical revision"
    );
}

#[test]
fn compaction_transcript_commit_rejects_superseded_owner() {
    let running = running_run();
    {
        let connection = running.store.inner.connection.lock().unwrap();
        connection
            .execute(
                "UPDATE owner_leases SET expires_at=?1 WHERE seat_id=?2",
                rusqlite::params![chrono::Utc::now().to_rfc3339(), running.seat.to_string()],
            )
            .unwrap();
    }
    running
        .store
        .acquire_owner(
            running.project,
            running.seat,
            "replacement-owner",
            Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(5)),
        )
        .unwrap();

    let result = running.store.commit_transcript_for_current_owner(
        CommandId::new(),
        running.run,
        ArtifactRef {
            path: ProjectRelativePath::new("transcript/summary.json").unwrap(),
            content_hash: ContentHash::sha256(b"summary"),
            media_type: Some("application/json".to_owned()),
        },
        1,
        running.fence,
    );

    assert!(matches!(result, Err(StoreError::StaleFence)));
    assert_eq!(
        running.store.transcripts_for_run(running.run).unwrap(),
        Vec::new()
    );
}
