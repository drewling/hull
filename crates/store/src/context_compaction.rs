use super::{
    Actor, AggregateId, AttemptId, CheckpointInvalidationReason, CommandId, ContentHash,
    DomainEvent, EventCursor, Generation, OwnerFence, ProjectId, RunId, Scope, SeatId, Store,
    StoreError, Timestamp, TranscriptRecord, append_event, next_aggregate_version, parse_id,
    payload_hash, replay_receipt, save_receipt, validate_fence,
};
use hull_core::MessageId;
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};
use serde::{Deserialize, Serialize};

/// Immutable metadata for a content-addressed prompt summary admitted for one seat.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ContextCheckpointAdmission {
    pub project: ProjectId,
    pub seat: SeatId,
    pub revision: u64,
    pub checkpoint_hash: ContentHash,
    pub parent_hash: Option<ContentHash>,
    pub authority_run: RunId,
    pub authority_attempt: AttemptId,
    pub source_run: RunId,
    pub source_attempt: AttemptId,
    pub source_high_water: Option<u64>,
    pub source_transcript_fingerprint: ContentHash,
    pub covered_message_count: u64,
    pub covered_through: Option<MessageId>,
    pub source_prefix_hash: ContentHash,
    pub owner_generation: Generation,
    pub format_version: u32,
    pub summary_version: u32,
}

/// Stable fingerprint of one run's committed transcript snapshot.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ContextTranscriptSnapshot {
    pub high_water: Option<u64>,
    pub fingerprint: ContentHash,
}

/// Fenced compare-and-invalidate request for a definitively unusable checkpoint artifact.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct InvalidateContextCheckpointInput {
    pub command_id: CommandId,
    pub project: ProjectId,
    pub seat: SeatId,
    pub authority_run: RunId,
    pub authority_attempt: AttemptId,
    pub owner: OwnerFence,
    /// Highest revision ever admitted, including invalidated rows.
    pub expected_revision: u64,
    /// Current independently admitted tip observed by the caller.
    pub expected_valid_tip: Option<ContentHash>,
    pub observed_revision: u64,
    pub observed_hash: ContentHash,
    pub reason: CheckpointInvalidationReason,
    pub now: Timestamp,
}

/// Durable receipt for an invalidation event and the checkpoint it made unusable.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ContextCheckpointInvalidationReceipt {
    pub command_id: CommandId,
    pub project: ProjectId,
    pub seat: SeatId,
    pub revision: u64,
    pub reason: CheckpointInvalidationReason,
    pub invalidated_revisions: Vec<u64>,
    pub cursor: EventCursor,
}

impl Store {
    /// Returns whether a checkpoint subject is a registered seat.
    ///
    /// `Ok(false)` is reserved for a seat ID that is not currently registered and has no
    /// checkpoint or invalidation history, preserving legacy task owners that do not have seat
    /// rows. A seat in another project, or an absent seat with retained checkpoint history,
    /// remains an error.
    ///
    /// # Errors
    /// Returns `ProjectNotFound` for an unknown project, `SeatNotFound` for a foreign seat or
    /// retained checkpoint history without its seat row, and a database/record error otherwise.
    pub fn context_checkpoint_subject_is_registered(
        &self,
        project: ProjectId,
        seat: SeatId,
    ) -> Result<bool, StoreError> {
        self.with_connection(|connection| {
            let project_exists: bool = connection.query_row(
                "SELECT EXISTS(SELECT 1 FROM projects WHERE id=?1)",
                [project.to_string()],
                |row| row.get(0),
            )?;
            if !project_exists {
                return Err(StoreError::ProjectNotFound);
            }

            let seat_project: Option<String> = connection
                .query_row(
                    "SELECT project_id FROM seats WHERE id=?1",
                    [seat.to_string()],
                    |row| row.get(0),
                )
                .optional()?;
            if let Some(seat_project) = seat_project {
                return if parse_id::<ProjectId>(&seat_project)? == project {
                    Ok(true)
                } else {
                    Err(StoreError::SeatNotFound)
                };
            }

            let has_history: bool = connection.query_row(
                "SELECT EXISTS(
                     SELECT 1 FROM context_compaction_checkpoints
                      WHERE project_id=?1 AND seat_id=?2
                     UNION ALL
                     SELECT 1 FROM context_compaction_checkpoint_invalidations
                      WHERE project_id=?1 AND seat_id=?2
                 )",
                params![project.to_string(), seat.to_string()],
                |row| row.get(0),
            )?;
            if has_history {
                return Err(StoreError::SeatNotFound);
            }
            Ok(false)
        })
    }

    /// Returns transcript rows and their fingerprint from the same Store read snapshot.
    ///
    /// # Errors
    /// Returns `RunNotFound` for an unknown run or a database/record decoding error.
    pub fn context_transcripts_with_snapshot(
        &self,
        run: RunId,
    ) -> Result<(Vec<TranscriptRecord>, ContextTranscriptSnapshot), StoreError> {
        self.with_connection(|connection| load_transcript_source(connection, run))
    }

    /// Lists only checkpoint metadata that crossed the Store admission fence.
    ///
    /// # Errors
    /// Returns an error when the project or seat is outside the requested scope or stored metadata
    /// cannot be decoded.
    pub fn context_checkpoint_admissions(
        &self,
        project: ProjectId,
        seat: SeatId,
    ) -> Result<Vec<ContextCheckpointAdmission>, StoreError> {
        self.with_connection(|connection| {
            let belongs: bool = connection.query_row(
                "SELECT EXISTS(SELECT 1 FROM seats WHERE id=?1 AND project_id=?2)",
                params![seat.to_string(), project.to_string()],
                |row| row.get(0),
            )?;
            if !belongs {
                return Err(StoreError::SeatNotFound);
            }
            let mut statement = connection.prepare(
                "SELECT revision,checkpoint_hash,parent_hash,authority_run,authority_attempt,
                        source_run,source_attempt,
                        source_high_water,source_transcript_fingerprint,
                        covered_message_count,covered_through,
                        source_prefix_hash,owner_generation,format_version,summary_version
                   FROM context_compaction_checkpoints
                  WHERE project_id=?1 AND seat_id=?2
                    AND authority_run IS NOT NULL
                    AND NOT EXISTS (
                        SELECT 1 FROM context_compaction_checkpoint_invalidations i
                         WHERE i.project_id=context_compaction_checkpoints.project_id
                           AND i.seat_id=context_compaction_checkpoints.seat_id
                           AND i.checkpoint_revision=context_compaction_checkpoints.revision
                    )
                  ORDER BY revision ASC",
            )?;
            let rows =
                statement.query_map(params![project.to_string(), seat.to_string()], |row| {
                    Ok((
                        row.get::<_, i64>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, Option<String>>(2)?,
                        row.get::<_, String>(3)?,
                        row.get::<_, String>(4)?,
                        row.get::<_, String>(5)?,
                        row.get::<_, String>(6)?,
                        row.get::<_, Option<i64>>(7)?,
                        row.get::<_, String>(8)?,
                        row.get::<_, i64>(9)?,
                        row.get::<_, Option<String>>(10)?,
                        row.get::<_, String>(11)?,
                        row.get::<_, i64>(12)?,
                        row.get::<_, i64>(13)?,
                        row.get::<_, i64>(14)?,
                    ))
                })?;
            rows.map(|row| {
                let (
                    revision,
                    checkpoint_hash,
                    parent_hash,
                    authority_run,
                    authority_attempt,
                    source_run,
                    source_attempt,
                    source_high_water,
                    source_transcript_fingerprint,
                    covered_message_count,
                    covered_through,
                    source_prefix_hash,
                    owner_generation,
                    format_version,
                    summary_version,
                ) = row?;
                Ok(ContextCheckpointAdmission {
                    project,
                    seat,
                    revision: positive_u64(revision)?,
                    checkpoint_hash: parse_content_hash(checkpoint_hash)?,
                    parent_hash: parent_hash.map(parse_content_hash).transpose()?,
                    authority_run: parse_id(&authority_run)?,
                    authority_attempt: parse_id(&authority_attempt)?,
                    source_run: parse_id(&source_run)?,
                    source_attempt: parse_id(&source_attempt)?,
                    source_high_water: source_high_water.map(nonnegative_u64).transpose()?,
                    source_transcript_fingerprint: parse_content_hash(
                        source_transcript_fingerprint,
                    )?,
                    covered_message_count: nonnegative_u64(covered_message_count)?,
                    covered_through: covered_through.map(|value| parse_id(&value)).transpose()?,
                    source_prefix_hash: parse_content_hash(source_prefix_hash)?,
                    owner_generation: Generation::new(positive_u64(owner_generation)?).map_err(
                        |source| StoreError::caused(StoreError::MalformedRecord, source),
                    )?,
                    format_version: positive_u32(format_version)?,
                    summary_version: positive_u32(summary_version)?,
                })
            })
            .collect()
        })
    }

    /// Returns the highest revision ever admitted, including rows later invalidated.
    ///
    /// # Errors
    /// Returns `SeatNotFound` for a seat outside the project or a database/record decoding error.
    pub fn context_checkpoint_revision(
        &self,
        project: ProjectId,
        seat: SeatId,
    ) -> Result<u64, StoreError> {
        self.with_connection(|connection| {
            let belongs: bool = connection.query_row(
                "SELECT EXISTS(SELECT 1 FROM seats WHERE id=?1 AND project_id=?2)",
                params![seat.to_string(), project.to_string()],
                |row| row.get(0),
            )?;
            if !belongs {
                return Err(StoreError::SeatNotFound);
            }
            checkpoint_max_revision(connection, project, seat)
        })
    }

    /// Invalidates one definitively unusable checkpoint artifact.
    ///
    /// The immutable checkpoint rows and files are retained. The immediate transaction checks
    /// the observed valid tip and max-ever revision, then commits its invalidation row, project
    /// event, and command receipt together.
    ///
    /// # Errors
    /// Returns a conflict when the observed tip or revision is stale, an invalid-transition error
    /// for an invalid owner fence, or a database/record error on failed persistence.
    pub fn invalidate_context_checkpoint(
        &self,
        input: &InvalidateContextCheckpointInput,
    ) -> Result<ContextCheckpointInvalidationReceipt, StoreError> {
        if input.owner.seat != input.seat
            || input.expected_revision > i64::MAX as u64
            || input.observed_revision == 0
            || input.observed_revision > input.expected_revision
        {
            return Err(StoreError::InvalidTransition);
        }
        let command_hash = payload_hash(
            "invalidate_context_checkpoint",
            &(
                input.project,
                input.seat,
                input.authority_run,
                input.authority_attempt,
                input.owner,
                input.expected_revision,
                input.expected_valid_tip.as_ref(),
                input.observed_revision,
                &input.observed_hash,
                input.reason,
            ),
        )?;
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let receipt = invalidate_checkpoint_in_transaction(&transaction, input, &command_hash)?;
            transaction.commit()?;
            Ok(receipt)
        })
    }
}

fn invalidate_checkpoint_in_transaction(
    transaction: &Transaction<'_>,
    input: &InvalidateContextCheckpointInput,
    command_hash: &ContentHash,
) -> Result<ContextCheckpointInvalidationReceipt, StoreError> {
    super::execution::validate_run_project(transaction, input.authority_run, input.project)?;
    let attempt_belongs_to_run: bool = transaction.query_row(
        "SELECT EXISTS(SELECT 1 FROM attempts WHERE run_id=?1 AND attempt_id=?2)",
        params![
            input.authority_run.to_string(),
            input.authority_attempt.to_string()
        ],
        |row| row.get(0),
    )?;
    if !attempt_belongs_to_run {
        return Err(StoreError::AttemptNotFound);
    }
    if let Some(receipt) = replay_receipt::<ContextCheckpointInvalidationReceipt>(
        transaction,
        input.command_id,
        command_hash,
    )? {
        return Ok(receipt);
    }
    validate_fence(transaction, input.owner)?;
    super::seat_view::ensure_automatic_admission(
        transaction,
        input.project,
        input.seat,
        input.now,
    )?;
    let max_revision = checkpoint_max_revision(transaction, input.project, input.seat)?;
    if max_revision != input.expected_revision
        || active_checkpoint_tip(transaction, input.project, input.seat)?
            != input.expected_valid_tip
    {
        return Err(StoreError::RevisionConflict);
    }

    ensure_active_observed_checkpoint(transaction, input)?;
    let scope = Scope::new(input.project, None, None).map_err(|_| StoreError::MalformedRecord)?;
    let aggregate_version = next_aggregate_version(transaction, "seat", &input.seat.to_string())?;
    let cursor = append_event(
        transaction,
        &scope,
        AggregateId::Seat(input.seat),
        aggregate_version,
        input.command_id,
        Actor::System,
        DomainEvent::ContextCheckpointInvalidated {
            revision: input.observed_revision,
            reason: input.reason,
        },
    )?;
    let reason = invalidation_reason_text(input.reason);
    let receipt = ContextCheckpointInvalidationReceipt {
        command_id: input.command_id,
        project: input.project,
        seat: input.seat,
        revision: input.observed_revision,
        reason: input.reason,
        invalidated_revisions: vec![input.observed_revision],
        cursor,
    };
    // The invalidation rows reference the durable command receipt. Save it first, in the same
    // transaction, so the immediate foreign key is satisfied without weakening it.
    save_receipt(transaction, command_hash, &receipt)?;
    transaction.execute(
        "INSERT OR IGNORE INTO context_compaction_checkpoint_invalidations(
             project_id,seat_id,checkpoint_revision,checkpoint_hash,
             root_revision,root_hash,reason,command_id,event_cursor
         ) VALUES(?1,?2,?3,?4,?3,?4,?5,?6,?7)",
        params![
            input.project.to_string(),
            input.seat.to_string(),
            i64::try_from(input.observed_revision)
                .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
            input.observed_hash.as_str(),
            reason,
            input.command_id.to_string(),
            i64::try_from(cursor.get())
                .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
        ],
    )?;
    Ok(receipt)
}

fn ensure_active_observed_checkpoint(
    transaction: &Transaction<'_>,
    input: &InvalidateContextCheckpointInput,
) -> Result<(), StoreError> {
    let observed_root_is_active: bool = transaction.query_row(
        "SELECT EXISTS(
            SELECT 1 FROM context_compaction_checkpoints c
             WHERE c.project_id=?1 AND c.seat_id=?2 AND c.revision=?3 AND c.checkpoint_hash=?4
               AND NOT EXISTS (
                   SELECT 1 FROM context_compaction_checkpoint_invalidations i
                    WHERE i.project_id=c.project_id AND i.seat_id=c.seat_id
                      AND i.checkpoint_revision=c.revision AND i.checkpoint_hash=c.checkpoint_hash
               )
        )",
        params![
            input.project.to_string(),
            input.seat.to_string(),
            i64::try_from(input.observed_revision)
                .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
            input.observed_hash.as_str(),
        ],
        |row| row.get(0),
    )?;
    if observed_root_is_active {
        Ok(())
    } else {
        Err(StoreError::RevisionConflict)
    }
}

fn checkpoint_max_revision(
    connection: &Connection,
    project: ProjectId,
    seat: SeatId,
) -> Result<u64, StoreError> {
    let revision: Option<i64> = connection.query_row(
        "SELECT MAX(revision) FROM context_compaction_checkpoints
          WHERE project_id=?1 AND seat_id=?2",
        params![project.to_string(), seat.to_string()],
        |row| row.get(0),
    )?;
    revision
        .map(positive_u64)
        .transpose()
        .map(|value| value.unwrap_or(0))
}

fn active_checkpoint_tip(
    connection: &Connection,
    project: ProjectId,
    seat: SeatId,
) -> Result<Option<ContentHash>, StoreError> {
    let hash: Option<String> = connection
        .query_row(
            "SELECT checkpoint_hash FROM context_compaction_checkpoints c
              WHERE project_id=?1 AND seat_id=?2
                AND NOT EXISTS (
                    SELECT 1 FROM context_compaction_checkpoint_invalidations i
                     WHERE i.project_id=c.project_id AND i.seat_id=c.seat_id
                       AND i.checkpoint_revision=c.revision
                )
              ORDER BY revision DESC LIMIT 1",
            params![project.to_string(), seat.to_string()],
            |row| row.get(0),
        )
        .optional()?;
    hash.map(parse_content_hash).transpose()
}

fn invalidation_reason_text(reason: CheckpointInvalidationReason) -> &'static str {
    match reason {
        CheckpointInvalidationReason::ArtifactMissing => "artifact_missing",
        CheckpointInvalidationReason::UnsafeArtifact => "unsafe_artifact",
        CheckpointInvalidationReason::ContentMismatch => "content_mismatch",
    }
}

fn parse_content_hash(value: String) -> Result<ContentHash, StoreError> {
    ContentHash::new(value)
        .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))
}

fn positive_u64(value: i64) -> Result<u64, StoreError> {
    let value = u64::try_from(value)
        .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?;
    if value == 0 {
        return Err(StoreError::MalformedRecord);
    }
    Ok(value)
}

pub(super) fn load_transcript_source(
    connection: &Connection,
    run: RunId,
) -> Result<(Vec<TranscriptRecord>, ContextTranscriptSnapshot), StoreError> {
    let exists: bool = connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM runs WHERE id=?1)",
        [run.to_string()],
        |row| row.get(0),
    )?;
    if !exists {
        return Err(StoreError::RunNotFound);
    }
    let mut statement = connection.prepare(
        "SELECT sequence,artifact_json FROM transcripts WHERE run_id=?1 ORDER BY sequence",
    )?;
    let rows = statement
        .query_map([run.to_string()], |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    let high_water = rows
        .last()
        .map(|(sequence, _)| nonnegative_u64(*sequence))
        .transpose()?;
    let snapshot_bytes = serde_json::to_vec(&(run, &rows))
        .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?;
    let records = rows
        .iter()
        .map(|(sequence, artifact_json)| {
            Ok(TranscriptRecord {
                run,
                sequence: nonnegative_u64(*sequence)?,
                artifact: serde_json::from_str(artifact_json)?,
                committed_at: None,
            })
        })
        .collect::<Result<Vec<_>, StoreError>>()?;
    Ok((
        records,
        ContextTranscriptSnapshot {
            high_water,
            fingerprint: ContentHash::sha256(&snapshot_bytes),
        },
    ))
}

fn nonnegative_u64(value: i64) -> Result<u64, StoreError> {
    u64::try_from(value).map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))
}

fn positive_u32(value: i64) -> Result<u32, StoreError> {
    u32::try_from(positive_u64(value)?)
        .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))
}

#[cfg(test)]
mod tests {
    use super::{InvalidateContextCheckpointInput, Store, StoreError};
    use hull_core::{
        Actor, AggregateId, ArtifactRef, AttemptId, AttemptRouteSnapshot,
        CheckpointInvalidationReason, CommandId, ContentHash, DomainEvent, EventCursor, MessageId,
        OwnerFence, ProjectId, ProjectRelativePath, QueueItemId, RunContext, RunId, Scope, SeatId,
        SourceRevision, TaskId, Timestamp,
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
        let first =
            seed_legacy_checkpoint(&running, 1, ContentHash::sha256(b"first summary"), None);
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
        let first =
            seed_legacy_checkpoint(&running, 1, ContentHash::sha256(b"first summary"), None);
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
}
