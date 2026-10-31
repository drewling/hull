use super::{
    Actor, AggregateId, AttemptId, CheckpointInvalidationReason, CommandId, ContentHash,
    DomainEvent, EventCursor, Generation, OwnerFence, ProjectId, RunId, Scope, SeatId, Store,
    StoreError, Timestamp, TranscriptRecord, append_event, next_aggregate_version, parse_id,
    payload_hash, replay_receipt, save_receipt, validate_fence,
};
use hull_core::MessageId;
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};
use serde::{Deserialize, Serialize};

mod dividers;
pub use dividers::{ContextCheckpointDivider, ContextCheckpointDividerKind};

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

/// Store-side compare-and-admit request for an immutable context checkpoint.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AdmitContextCheckpointInput {
    pub project: ProjectId,
    pub seat: SeatId,
    pub authority_run: RunId,
    pub authority_attempt: AttemptId,
    pub source_run: RunId,
    pub source_attempt: AttemptId,
    pub owner: OwnerFence,
    pub expected_revision: u64,
    pub expected_parent: Option<ContentHash>,
    pub checkpoint_hash: ContentHash,
    pub source_high_water: Option<u64>,
    pub source_transcript_fingerprint: ContentHash,
    pub covered_message_count: u64,
    pub covered_through: Option<MessageId>,
    pub source_prefix_hash: ContentHash,
    pub format_version: u32,
    pub summary_version: u32,
    pub now: Timestamp,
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

/// Durable receipt for an invalidation event and all descendants it made unusable.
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

pub(super) fn migrate(connection: &mut Connection) -> Result<(), StoreError> {
    let mut version: i64 = connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
    if version > super::CURRENT_SCHEMA_VERSION {
        return Err(StoreError::MalformedRecord);
    }
    if version == 25 {
        migrate_25_to_26(connection)?;
        version = 26;
    }
    if version == 26 {
        migrate_26_to_27(connection)?;
        version = 27;
    }
    if version == 27 {
        migrate_27_to_28(connection)?;
        version = 28;
    }
    if version < 28 {
        return Err(StoreError::MalformedRecord);
    }
    Ok(())
}

fn migrate_25_to_26(connection: &mut Connection) -> Result<(), StoreError> {
    let transaction = connection.transaction_with_behavior(TransactionBehavior::Exclusive)?;
    transaction.execute_batch(
        "CREATE TABLE context_compaction_checkpoints(
             project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
             seat_id TEXT NOT NULL,
             revision INTEGER NOT NULL CHECK(revision > 0),
             checkpoint_hash TEXT NOT NULL,
             parent_hash TEXT,
             source_run TEXT NOT NULL,
             source_attempt TEXT NOT NULL,
             source_high_water INTEGER CHECK(source_high_water IS NULL OR source_high_water >= 0),
             source_transcript_fingerprint TEXT NOT NULL,
             covered_message_count INTEGER NOT NULL CHECK(covered_message_count >= 0),
             covered_through TEXT,
             source_prefix_hash TEXT NOT NULL,
             owner_generation INTEGER NOT NULL CHECK(owner_generation > 0),
             format_version INTEGER NOT NULL CHECK(format_version > 0),
             summary_version INTEGER NOT NULL CHECK(summary_version > 0),
             PRIMARY KEY(project_id,seat_id,revision),
             UNIQUE(project_id,seat_id,checkpoint_hash),
             FOREIGN KEY(source_run,source_attempt) REFERENCES attempts(run_id,attempt_id),
             FOREIGN KEY(project_id,seat_id,parent_hash)
                 REFERENCES context_compaction_checkpoints(project_id,seat_id,checkpoint_hash)
         );
             PRAGMA user_version=26;",
    )?;
    transaction.commit()?;
    Ok(())
}

fn migrate_26_to_27(connection: &mut Connection) -> Result<(), StoreError> {
    let transaction = connection.transaction_with_behavior(TransactionBehavior::Exclusive)?;
    transaction.execute_batch(
        "CREATE TABLE context_compaction_checkpoints_with_authority(
                 project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
                 seat_id TEXT NOT NULL,
                 revision INTEGER NOT NULL CHECK(revision > 0),
                 checkpoint_hash TEXT NOT NULL,
                 parent_hash TEXT,
                 authority_run TEXT NOT NULL,
                 authority_attempt TEXT NOT NULL,
                 source_run TEXT NOT NULL,
                 source_attempt TEXT NOT NULL,
                 source_high_water INTEGER CHECK(source_high_water IS NULL OR source_high_water >= 0),
                 source_transcript_fingerprint TEXT NOT NULL,
                 covered_message_count INTEGER NOT NULL CHECK(covered_message_count >= 0),
                 covered_through TEXT,
                 source_prefix_hash TEXT NOT NULL,
                 owner_generation INTEGER NOT NULL CHECK(owner_generation > 0),
                 format_version INTEGER NOT NULL CHECK(format_version > 0),
                 summary_version INTEGER NOT NULL CHECK(summary_version > 0),
                 PRIMARY KEY(project_id,seat_id,revision),
                 UNIQUE(project_id,seat_id,checkpoint_hash),
                 FOREIGN KEY(authority_run,authority_attempt) REFERENCES attempts(run_id,attempt_id),
                 FOREIGN KEY(source_run,source_attempt) REFERENCES attempts(run_id,attempt_id),
                 FOREIGN KEY(project_id,seat_id,parent_hash)
                     REFERENCES context_compaction_checkpoints_with_authority(project_id,seat_id,checkpoint_hash)
             );
             INSERT INTO context_compaction_checkpoints_with_authority(
                 project_id,seat_id,revision,checkpoint_hash,parent_hash,
                 authority_run,authority_attempt,source_run,source_attempt,
                 source_high_water,source_transcript_fingerprint,covered_message_count,
                 covered_through,source_prefix_hash,owner_generation,format_version,summary_version
             )
             SELECT project_id,seat_id,revision,checkpoint_hash,parent_hash,
                    source_run,source_attempt,source_run,source_attempt,
                    source_high_water,source_transcript_fingerprint,covered_message_count,
                    covered_through,source_prefix_hash,owner_generation,format_version,summary_version
               FROM context_compaction_checkpoints
              ORDER BY project_id,seat_id,revision;
             DROP TABLE context_compaction_checkpoints;
             ALTER TABLE context_compaction_checkpoints_with_authority
                 RENAME TO context_compaction_checkpoints;
             PRAGMA user_version=27;",
    )?;
    transaction.commit()?;
    Ok(())
}

fn migrate_27_to_28(connection: &mut Connection) -> Result<(), StoreError> {
    let transaction = connection.transaction_with_behavior(TransactionBehavior::Exclusive)?;
    transaction.execute_batch(
        "CREATE TABLE IF NOT EXISTS context_compaction_checkpoint_invalidations(
                 project_id TEXT NOT NULL,
                 seat_id TEXT NOT NULL,
                 checkpoint_revision INTEGER NOT NULL CHECK(checkpoint_revision > 0),
                 checkpoint_hash TEXT NOT NULL,
                 root_revision INTEGER NOT NULL CHECK(root_revision > 0),
                 root_hash TEXT NOT NULL,
                 reason TEXT NOT NULL CHECK(reason IN ('artifact_missing','unsafe_artifact','content_mismatch')),
                 command_id TEXT NOT NULL REFERENCES receipts(command_id),
                 event_cursor INTEGER NOT NULL REFERENCES events(cursor),
                 PRIMARY KEY(project_id,seat_id,checkpoint_revision),
                 FOREIGN KEY(project_id,seat_id,checkpoint_revision)
                     REFERENCES context_compaction_checkpoints(project_id,seat_id,revision)
             );
             CREATE INDEX IF NOT EXISTS context_compaction_invalidations_by_command
                 ON context_compaction_checkpoint_invalidations(command_id);
             PRAGMA user_version=28;",
    )?;
    transaction.commit()?;
    Ok(())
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

    /// Returns a fingerprint and high-water mark for the run's committed transcript references.
    ///
    /// # Errors
    /// Returns `RunNotFound` for an unknown run or a database/record decoding error.
    pub fn context_transcript_snapshot(
        &self,
        run: RunId,
    ) -> Result<ContextTranscriptSnapshot, StoreError> {
        self.with_connection(|connection| {
            load_transcript_source(connection, run).map(|(_, snapshot)| snapshot)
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

    /// Returns whether checkpoint history has been invalidated without a later valid admission.
    ///
    /// Invalidation remains relevant across retries even when there is no active checkpoint,
    /// because a future request must not dispatch an uncounted reconstruction of that history.
    ///
    /// # Errors
    /// Returns `SeatNotFound` for a seat outside the project or a database error.
    pub fn context_checkpoint_recovery_required(
        &self,
        project: ProjectId,
        seat: SeatId,
    ) -> Result<bool, StoreError> {
        self.with_connection(|connection| {
            let belongs: bool = connection.query_row(
                "SELECT EXISTS(SELECT 1 FROM seats WHERE id=?1 AND project_id=?2)",
                params![seat.to_string(), project.to_string()],
                |row| row.get(0),
            )?;
            if !belongs {
                return Err(StoreError::SeatNotFound);
            }
            connection
                .query_row(
                    "SELECT EXISTS(
                         SELECT 1
                           FROM context_compaction_checkpoint_invalidations
                          WHERE project_id=?1 AND seat_id=?2
                     ) AND NOT EXISTS(
                         SELECT 1
                           FROM context_compaction_checkpoints checkpoint
                          WHERE checkpoint.project_id=?1 AND checkpoint.seat_id=?2
                            AND checkpoint.revision > (
                                SELECT MAX(root_revision)
                                  FROM context_compaction_checkpoint_invalidations
                                 WHERE project_id=?1 AND seat_id=?2
                            )
                            AND NOT EXISTS (
                                SELECT 1
                                  FROM context_compaction_checkpoint_invalidations invalidation
                                 WHERE invalidation.project_id=checkpoint.project_id
                                   AND invalidation.seat_id=checkpoint.seat_id
                                   AND invalidation.checkpoint_revision=checkpoint.revision
                            )
                     )",
                    params![project.to_string(), seat.to_string()],
                    |row| row.get(0),
                )
                .map_err(StoreError::from)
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

    /// Invalidates a definitively unusable checkpoint and every admitted descendant.
    ///
    /// The immutable checkpoint rows and files are retained. The immediate transaction checks
    /// the current authority, observed valid tip, and max-ever revision, then commits the
    /// invalidation rows, project event, and command receipt together.
    ///
    /// # Errors
    /// Returns a conflict when the observed tip or revision is stale, an invalid-transition error
    /// when the authority is no longer active, `InvalidOperationPermit` when the capability does
    /// not belong to the input project/Store or is bound to another run, or a database/record error
    /// on failed persistence.
    pub fn invalidate_context_checkpoint(
        &self,
        input: &InvalidateContextCheckpointInput,
        operation: &super::ProjectOperationRef,
    ) -> Result<ContextCheckpointInvalidationReceipt, StoreError> {
        let _operation_use = if operation.project() == input.project {
            operation.enter_run(self, input.authority_run)?
        } else {
            return Err(StoreError::InvalidOperationPermit);
        };
        #[cfg(test)]
        tests::checkpoint_operation_pause::wait(input.project);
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

    /// Atomically admits a durable immutable summary after validating its source and owner fences.
    ///
    /// The caller writes and verifies the content-addressed artifact before calling this method.
    /// The immediate transaction serializes admission with owner/control changes, cancellation,
    /// attempt finalization, and transcript writes.
    ///
    /// # Errors
    /// Returns a conflict for a stale revision, parent, source high-water, or fence, and an
    /// invalid-transition error when the run or attempt is no longer active. Returns
    /// `InvalidOperationPermit` when the capability does not belong to the input project/Store or
    /// is bound to another run.
    pub fn admit_context_checkpoint(
        &self,
        input: AdmitContextCheckpointInput,
        operation: &super::ProjectOperationRef,
    ) -> Result<ContextCheckpointAdmission, StoreError> {
        let _operation_use = if operation.project() == input.project {
            operation.enter_run(self, input.authority_run)?
        } else {
            return Err(StoreError::InvalidOperationPermit);
        };
        #[cfg(test)]
        tests::checkpoint_operation_pause::wait(input.project);
        if input.owner.seat != input.seat
            || input.covered_message_count == 0
            || input.covered_message_count > i64::MAX as u64
            || input.covered_through.is_none()
            || input.format_version == 0
            || input.summary_version == 0
        {
            return Err(StoreError::InvalidTransition);
        }
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            validate_fence(&transaction, input.owner)?;
            super::seat_view::ensure_automatic_admission(
                &transaction,
                input.project,
                input.seat,
                input.now,
            )?;
            let seat_belongs: bool = transaction.query_row(
                "SELECT EXISTS(SELECT 1 FROM seats WHERE id=?1 AND project_id=?2)",
                params![input.seat.to_string(), input.project.to_string()],
                |row| row.get(0),
            )?;
            if !seat_belongs {
                return Err(StoreError::SeatNotFound);
            }
            validate_checkpoint_authority_and_source(&transaction, &input)?;
            let current_revision = validate_checkpoint_parent(&transaction, &input)?;
            let revision = current_revision
                .checked_add(1)
                .ok_or(StoreError::MalformedRecord)?;
            let scope =
                Scope::new(input.project, None, None).map_err(|_| StoreError::MalformedRecord)?;
            let aggregate_version =
                next_aggregate_version(&transaction, "seat", &input.seat.to_string())?;
            append_event(
                &transaction,
                &scope,
                AggregateId::Seat(input.seat),
                aggregate_version,
                CommandId::new(),
                Actor::System,
                DomainEvent::ContextCheckpointAutomaticallyAdmitted {
                    revision,
                    checkpoint_hash: input.checkpoint_hash.clone(),
                    parent_hash: input.expected_parent.clone(),
                    source_run: input.source_run,
                    source_attempt: input.source_attempt,
                },
            )?;
            insert_checkpoint_row(&transaction, &input, revision)?;
            transaction.commit()?;
            Ok(ContextCheckpointAdmission {
                project: input.project,
                seat: input.seat,
                revision,
                checkpoint_hash: input.checkpoint_hash.clone(),
                parent_hash: input.expected_parent.clone(),
                authority_run: input.authority_run,
                authority_attempt: input.authority_attempt,
                source_run: input.source_run,
                source_attempt: input.source_attempt,
                source_high_water: input.source_high_water,
                source_transcript_fingerprint: input.source_transcript_fingerprint,
                covered_message_count: input.covered_message_count,
                covered_through: input.covered_through,
                source_prefix_hash: input.source_prefix_hash.clone(),
                owner_generation: input.owner.generation,
                format_version: input.format_version,
                summary_version: input.summary_version,
            })
        })
    }
}

fn invalidate_checkpoint_in_transaction(
    transaction: &Transaction<'_>,
    input: &InvalidateContextCheckpointInput,
    command_hash: &ContentHash,
) -> Result<ContextCheckpointInvalidationReceipt, StoreError> {
    super::execution::validate_operation_run(transaction, input.authority_run, input.project)?;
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
    validate_invalidation_authority(transaction, input)?;
    let max_revision = checkpoint_max_revision(transaction, input.project, input.seat)?;
    if max_revision != input.expected_revision
        || active_checkpoint_tip(transaction, input.project, input.seat)?
            != input.expected_valid_tip
    {
        return Err(StoreError::RevisionConflict);
    }

    let relations = checkpoint_relations(transaction, input.project, input.seat)?;
    ensure_active_observed_checkpoint(transaction, input, &relations)?;
    let invalidated = checkpoint_descendants(&relations, input.observed_revision)?;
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
        invalidated_revisions: invalidated
            .iter()
            .map(|(revision, _, _)| *revision)
            .collect(),
        cursor,
    };
    // The invalidation rows reference the durable command receipt. Save it first, in the same
    // transaction, so the immediate foreign key is satisfied without weakening it.
    save_receipt(transaction, command_hash, &receipt)?;
    for (revision, hash, _) in &invalidated {
        transaction.execute(
            "INSERT OR IGNORE INTO context_compaction_checkpoint_invalidations(
                 project_id,seat_id,checkpoint_revision,checkpoint_hash,
                 root_revision,root_hash,reason,command_id,event_cursor
             ) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9)",
            params![
                input.project.to_string(),
                input.seat.to_string(),
                i64::try_from(*revision)
                    .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
                hash,
                i64::try_from(input.observed_revision)
                    .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
                input.observed_hash.as_str(),
                reason,
                input.command_id.to_string(),
                i64::try_from(cursor.get())
                    .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
            ],
        )?;
    }
    Ok(receipt)
}

fn ensure_active_observed_checkpoint(
    transaction: &Transaction<'_>,
    input: &InvalidateContextCheckpointInput,
    relations: &[(u64, String, Option<String>)],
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
    if observed_root_is_active
        && relations.iter().any(|(revision, hash, _)| {
            *revision == input.observed_revision && hash == input.observed_hash.as_str()
        })
    {
        Ok(())
    } else {
        Err(StoreError::RevisionConflict)
    }
}

fn validate_invalidation_authority(
    transaction: &Transaction<'_>,
    input: &InvalidateContextCheckpointInput,
) -> Result<(), StoreError> {
    let authority: Option<(String, String, String, i64, String)> = transaction
        .query_row(
            "SELECT r.project_id,r.state,a.state,a.owner_generation,a.owner_seat
               FROM runs r JOIN attempts a ON a.run_id=r.id
              WHERE r.id=?1 AND a.attempt_id=?2",
            params![
                input.authority_run.to_string(),
                input.authority_attempt.to_string()
            ],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                ))
            },
        )
        .optional()?;
    let Some((project, run_state, attempt_state, generation, seat)) = authority else {
        return Err(StoreError::AttemptNotFound);
    };
    if parse_id::<ProjectId>(&project)? != input.project
        || run_state != "running"
        || attempt_state != "running"
        || positive_u64(generation)? != input.owner.generation.get()
        || parse_id::<SeatId>(&seat)? != input.seat
    {
        return Err(StoreError::InvalidTransition);
    }
    Ok(())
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

fn checkpoint_relations(
    connection: &Connection,
    project: ProjectId,
    seat: SeatId,
) -> Result<Vec<(u64, String, Option<String>)>, StoreError> {
    let mut statement = connection.prepare(
        "SELECT revision,checkpoint_hash,parent_hash FROM context_compaction_checkpoints
          WHERE project_id=?1 AND seat_id=?2 ORDER BY revision",
    )?;
    let rows = statement.query_map(params![project.to_string(), seat.to_string()], |row| {
        Ok((
            row.get::<_, i64>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, Option<String>>(2)?,
        ))
    })?;
    rows.map(|row| {
        let (revision, hash, parent) = row?;
        Ok((positive_u64(revision)?, hash, parent))
    })
    .collect()
}

fn checkpoint_descendants(
    relations: &[(u64, String, Option<String>)],
    root_revision: u64,
) -> Result<Vec<(u64, String, Option<String>)>, StoreError> {
    let root_hash = relations
        .iter()
        .find(|(revision, _, _)| *revision == root_revision)
        .map(|(_, hash, _)| hash.clone())
        .ok_or(StoreError::RevisionConflict)?;
    let mut invalid_hashes = std::collections::BTreeSet::from([root_hash]);
    loop {
        let before = invalid_hashes.len();
        for (_, hash, parent) in relations {
            if parent
                .as_ref()
                .is_some_and(|parent| invalid_hashes.contains(parent))
            {
                invalid_hashes.insert(hash.clone());
            }
        }
        if before == invalid_hashes.len() {
            break;
        }
    }
    Ok(relations
        .iter()
        .filter(|(_, hash, _)| invalid_hashes.contains(hash))
        .cloned()
        .collect())
}

fn invalidation_reason_text(reason: CheckpointInvalidationReason) -> &'static str {
    match reason {
        CheckpointInvalidationReason::ArtifactMissing => "artifact_missing",
        CheckpointInvalidationReason::UnsafeArtifact => "unsafe_artifact",
        CheckpointInvalidationReason::ContentMismatch => "content_mismatch",
    }
}

fn validate_checkpoint_authority_and_source(
    transaction: &Transaction<'_>,
    input: &AdmitContextCheckpointInput,
) -> Result<(), StoreError> {
    let authority: Option<(String, String)> = transaction
        .query_row(
            "SELECT project_id,state FROM runs WHERE id=?1",
            [input.authority_run.to_string()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    let Some((run_project, run_state)) = authority else {
        return Err(StoreError::RunNotFound);
    };
    if parse_id::<ProjectId>(&run_project)? != input.project || run_state != "running" {
        return Err(StoreError::InvalidTransition);
    }

    let attempt: Option<(String, i64, String)> = transaction
        .query_row(
            "SELECT state,owner_generation,owner_seat FROM attempts
              WHERE run_id=?1 AND attempt_id=?2",
            params![
                input.authority_run.to_string(),
                input.authority_attempt.to_string()
            ],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?;
    let Some((attempt_state, attempt_generation, attempt_seat)) = attempt else {
        return Err(StoreError::AttemptNotFound);
    };
    if attempt_state != "running"
        || positive_u64(attempt_generation)? != input.owner.generation.get()
        || parse_id::<SeatId>(&attempt_seat)? != input.seat
    {
        return Err(StoreError::InvalidTransition);
    }

    let source: Option<(String, String, String, String)> = transaction
        .query_row(
            "SELECT r.project_id,r.state,a.owner_seat,a.state
               FROM runs r JOIN attempts a ON a.run_id=r.id
              WHERE r.id=?1 AND a.attempt_id=?2",
            params![
                input.source_run.to_string(),
                input.source_attempt.to_string()
            ],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .optional()?;
    let Some((source_project, source_run_state, source_seat, source_attempt_state)) = source else {
        return Err(StoreError::AttemptNotFound);
    };
    if parse_id::<ProjectId>(&source_project)? != input.project
        || parse_id::<SeatId>(&source_seat)? != input.seat
        || if input.source_run == input.authority_run
            && input.source_attempt == input.authority_attempt
        {
            source_run_state != "running" || source_attempt_state != "running"
        } else {
            source_run_state != "completed" || source_attempt_state != "completed"
        }
    {
        return Err(StoreError::InvalidTransition);
    }

    let (_, transcript_snapshot) = load_transcript_source(transaction, input.source_run)?;
    if transcript_snapshot.high_water != input.source_high_water
        || transcript_snapshot.fingerprint != input.source_transcript_fingerprint
    {
        return Err(StoreError::RevisionConflict);
    }
    Ok(())
}

fn validate_checkpoint_parent(
    transaction: &Transaction<'_>,
    input: &AdmitContextCheckpointInput,
) -> Result<u64, StoreError> {
    let current_revision: Option<i64> = transaction.query_row(
        "SELECT MAX(revision) FROM context_compaction_checkpoints
          WHERE project_id=?1 AND seat_id=?2",
        params![input.project.to_string(), input.seat.to_string()],
        |row| row.get(0),
    )?;
    let current_revision = current_revision.map(positive_u64).transpose()?.unwrap_or(0);
    let active_tip = active_checkpoint_tip(transaction, input.project, input.seat)?;
    if current_revision != input.expected_revision || active_tip != input.expected_parent {
        return Err(StoreError::RevisionConflict);
    }
    if let Some(parent) = &input.expected_parent {
        let parent_row: Option<(i64, i64)> = transaction
            .query_row(
                "SELECT covered_message_count,owner_generation
                   FROM context_compaction_checkpoints
                  WHERE project_id=?1 AND seat_id=?2 AND checkpoint_hash=?3",
                params![
                    input.project.to_string(),
                    input.seat.to_string(),
                    parent.to_string()
                ],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let has_child: bool = transaction.query_row(
            "SELECT EXISTS(SELECT 1 FROM context_compaction_checkpoints
              WHERE project_id=?1 AND seat_id=?2 AND parent_hash=?3
                AND NOT EXISTS (
                    SELECT 1 FROM context_compaction_checkpoint_invalidations i
                     WHERE i.project_id=context_compaction_checkpoints.project_id
                       AND i.seat_id=context_compaction_checkpoints.seat_id
                       AND i.checkpoint_revision=context_compaction_checkpoints.revision
                ))",
            params![
                input.project.to_string(),
                input.seat.to_string(),
                parent.to_string()
            ],
            |row| row.get(0),
        )?;
        let Some((parent_coverage, parent_generation)) = parent_row else {
            return Err(StoreError::RevisionConflict);
        };
        let parent_coverage = nonnegative_u64(parent_coverage)?;
        let parent_generation = positive_u64(parent_generation)?;
        let child_coverage = input.covered_message_count;
        let child_generation = input.owner.generation.get();
        if has_child
            || !checkpoint_frontier_advances(
                parent_coverage,
                parent_generation,
                child_coverage,
                child_generation,
            )
        {
            return Err(StoreError::RevisionConflict);
        }
    }
    Ok(current_revision)
}

fn checkpoint_frontier_advances(
    parent_coverage: u64,
    parent_generation: u64,
    child_coverage: u64,
    child_generation: u64,
) -> bool {
    child_coverage >= parent_coverage
        && child_generation >= parent_generation
        && (child_coverage > parent_coverage || child_generation > parent_generation)
}

fn insert_checkpoint_row(
    transaction: &Transaction<'_>,
    input: &AdmitContextCheckpointInput,
    revision: u64,
) -> Result<(), StoreError> {
    let db_revision = i64::try_from(revision)
        .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?;
    let db_generation = i64::try_from(input.owner.generation.get())
        .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?;
    let high_water = input
        .source_high_water
        .map(i64::try_from)
        .transpose()
        .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?;
    transaction.execute(
        "INSERT INTO context_compaction_checkpoints(
             project_id,seat_id,revision,checkpoint_hash,parent_hash,
             authority_run,authority_attempt,source_run,source_attempt,
             source_high_water,source_transcript_fingerprint,
             covered_message_count,covered_through,
             source_prefix_hash,owner_generation,format_version,summary_version
         ) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17)",
        params![
            input.project.to_string(),
            input.seat.to_string(),
            db_revision,
            input.checkpoint_hash.to_string(),
            input.expected_parent.as_ref().map(ToString::to_string),
            input.authority_run.to_string(),
            input.authority_attempt.to_string(),
            input.source_run.to_string(),
            input.source_attempt.to_string(),
            high_water,
            input.source_transcript_fingerprint.to_string(),
            i64::try_from(input.covered_message_count)
                .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
            input.covered_through.map(|id| id.to_string()),
            input.source_prefix_hash.to_string(),
            db_generation,
            i64::from(input.format_version),
            i64::from(input.summary_version),
        ],
    )?;
    Ok(())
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
    use super::{
        AdmitContextCheckpointInput, ContextCheckpointDividerKind,
        InvalidateContextCheckpointInput, Store, StoreError, checkpoint_frontier_advances,
    };
    use crate::ProjectOperationPermit;
    use hull_core::{
        Actor, AggregateId, ArtifactRef, AttemptId, AttemptRouteSnapshot, AttemptState,
        CheckpointInvalidationReason, CommandId, ContentHash, DomainEvent, EventCursor, OwnerFence,
        ProjectId, ProjectRelativePath, QueueItemId, RunContext, RunId, RunState, Scope, SeatId,
        SourceRevision, TaskId, Timestamp,
    };
    use std::sync::mpsc;
    use std::time::Duration;
    use tempfile::TempDir;

    pub(super) mod checkpoint_operation_pause {
        use super::ProjectId;
        use std::sync::{Mutex, mpsc};

        struct Pause {
            project: ProjectId,
            entered: mpsc::Sender<()>,
            resume: mpsc::Receiver<()>,
        }

        static PAUSE: Mutex<Option<Pause>> = Mutex::new(None);

        pub(super) struct Reset(ProjectId);

        impl Drop for Reset {
            fn drop(&mut self) {
                if let Ok(mut pause) = PAUSE.lock()
                    && pause.as_ref().is_some_and(|pause| pause.project == self.0)
                {
                    *pause = None;
                }
            }
        }

        pub(super) fn arm(
            project: ProjectId,
            entered: mpsc::Sender<()>,
            resume: mpsc::Receiver<()>,
        ) -> Reset {
            *PAUSE.lock().expect("checkpoint pause hook lock") = Some(Pause {
                project,
                entered,
                resume,
            });
            Reset(project)
        }

        pub(in crate::context_compaction) fn wait(project: ProjectId) {
            let pause = {
                let mut slot = PAUSE.lock().expect("checkpoint pause hook lock");
                if slot.as_ref().is_some_and(|pause| pause.project == project) {
                    slot.take()
                } else {
                    None
                }
            };
            if let Some(pause) = pause {
                let _ = pause.entered.send(());
                let _ = pause.resume.recv();
            }
        }
    }

    struct RunningRun {
        _directory: TempDir,
        operation: ProjectOperationPermit,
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
        let operation = store.begin_project_operation(project).unwrap();
        let operation_ref = operation.as_ref();
        let fence = store
            .acquire_owner(
                seat,
                "checkpoint-admission-test",
                Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(5)),
                &operation_ref,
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
                &operation_ref,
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
                &operation_ref,
            )
            .unwrap();
        RunningRun {
            _directory: directory,
            operation,
            store,
            project,
            seat,
            run,
            attempt,
            fence,
        }
    }

    fn admission_input(
        running: &RunningRun,
        expected_revision: u64,
        snapshot: &super::ContextTranscriptSnapshot,
    ) -> AdmitContextCheckpointInput {
        AdmitContextCheckpointInput {
            project: running.project,
            seat: running.seat,
            authority_run: running.run,
            authority_attempt: running.attempt,
            source_run: running.run,
            source_attempt: running.attempt,
            owner: running.fence,
            expected_revision,
            expected_parent: None,
            checkpoint_hash: ContentHash::sha256(b"summary artifact"),
            source_high_water: snapshot.high_water,
            source_transcript_fingerprint: snapshot.fingerprint.clone(),
            covered_message_count: 1,
            covered_through: Some(hull_core::MessageId::new()),
            source_prefix_hash: ContentHash::sha256(b"source prefix"),
            format_version: 1,
            summary_version: 1,
            now: Timestamp::from_utc(chrono::Utc::now()),
        }
    }

    fn admit_checkpoint(
        running: &RunningRun,
        input: AdmitContextCheckpointInput,
    ) -> Result<super::ContextCheckpointAdmission, StoreError> {
        running
            .store
            .admit_context_checkpoint(input, &running.operation.as_ref())
    }

    fn invalidate_checkpoint(
        running: &RunningRun,
        input: &InvalidateContextCheckpointInput,
    ) -> Result<super::ContextCheckpointInvalidationReceipt, StoreError> {
        running
            .store
            .invalidate_context_checkpoint(input, &running.operation.as_ref())
    }

    #[test]
    fn absent_legacy_owner_without_checkpoint_history_is_not_a_checkpoint_subject() {
        let running = running_run();
        let legacy_owner = SeatId::new();

        assert!(
            !running
                .store
                .context_checkpoint_subject_is_registered(running.project, legacy_owner)
                .unwrap()
        );
    }

    #[test]
    fn checkpoint_subject_lookup_rejects_a_missing_project() {
        let running = running_run();

        assert!(matches!(
            running
                .store
                .context_checkpoint_subject_is_registered(ProjectId::new(), SeatId::new()),
            Err(StoreError::ProjectNotFound)
        ));
    }

    #[test]
    fn checkpoint_subject_lookup_rejects_a_seat_from_another_project() {
        let running = running_run();
        let other_project = ProjectId::new();
        let other_seat = SeatId::new();
        running
            .store
            .create_project(CommandId::new(), other_project, "Other project")
            .unwrap();
        running
            .store
            .create_seat(
                CommandId::new(),
                other_project,
                other_seat,
                "Other seat",
                "worker",
            )
            .unwrap();

        assert!(matches!(
            running
                .store
                .context_checkpoint_subject_is_registered(running.project, other_seat),
            Err(StoreError::SeatNotFound)
        ));
    }

    #[test]
    fn checkpoint_subject_lookup_rejects_missing_seat_with_invalidation_history() {
        let running = running_run();
        let snapshot = running
            .store
            .context_transcript_snapshot(running.run)
            .unwrap();
        let admitted = admit_checkpoint(&running, admission_input(&running, 0, &snapshot)).unwrap();
        let input = invalidation_input(
            &running,
            1,
            Some(admitted.checkpoint_hash.clone()),
            1,
            admitted.checkpoint_hash,
            CommandId::new(),
        );
        invalidate_checkpoint(&running, &input).unwrap();

        running
            .store
            .with_connection(|connection| {
                connection.execute_batch("PRAGMA foreign_keys=OFF;")?;
                connection.execute("DELETE FROM seats WHERE id=?1", [running.seat.to_string()])?;
                connection.execute_batch("PRAGMA foreign_keys=ON;")?;
                Ok(())
            })
            .unwrap();

        assert!(matches!(
            running
                .store
                .context_checkpoint_subject_is_registered(running.project, running.seat),
            Err(StoreError::SeatNotFound)
        ));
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

    fn terminal_source_run(
        running: &RunningRun,
        project: ProjectId,
        seat: SeatId,
    ) -> (RunId, AttemptId) {
        source_run_with_state(
            running,
            project,
            seat,
            AttemptState::Completed,
            RunState::Completed,
        )
    }

    fn source_run_with_state(
        running: &RunningRun,
        project: ProjectId,
        seat: SeatId,
        attempt_state: AttemptState,
        run_state: RunState,
    ) -> (RunId, AttemptId) {
        let source_operation = running.store.begin_project_operation(project).unwrap();
        let source_operation_ref = source_operation.as_ref();
        let task = TaskId::new();
        running
            .store
            .create_task(
                CommandId::new(),
                project,
                task,
                "Source history",
                QueueItemId::new(),
                seat,
            )
            .unwrap();
        let source_fence = if project == running.project && seat == running.seat {
            running.fence
        } else {
            running
                .store
                .acquire_owner(
                    seat,
                    "checkpoint-source-test",
                    Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(5)),
                    &source_operation_ref,
                )
                .unwrap()
                .fence
        };
        let revision = SourceRevision::new(
            ProjectRelativePath::new("source.md").unwrap(),
            ContentHash::sha256(b"source"),
        );
        let run = RunId::new();
        running
            .store
            .begin_run(
                CommandId::new(),
                RunContext::new(
                    run,
                    task,
                    Scope::new(project, None, None).unwrap(),
                    source_fence,
                    vec![revision.clone()],
                ),
                &source_operation_ref,
            )
            .unwrap();
        let attempt = AttemptId::new();
        running
            .store
            .start_attempt(
                CommandId::new(),
                run,
                attempt,
                AttemptRouteSnapshot {
                    provider: "fixture".into(),
                    route: "fixture-route".into(),
                    model: "fixture-model".into(),
                    source_revision: revision,
                    credential_ref: None,
                },
                source_fence,
                &source_operation_ref,
            )
            .unwrap();
        source_operation.bind_generation(run, attempt).unwrap();
        running
            .store
            .transition_attempt(
                CommandId::new(),
                run,
                attempt,
                attempt_state,
                source_fence,
                &source_operation_ref,
            )
            .unwrap();
        running
            .store
            .transition_run(
                CommandId::new(),
                run,
                run_state,
                source_fence,
                &source_operation_ref,
            )
            .unwrap();
        if run_state == RunState::Uncertain {
            drop(source_operation);
        } else {
            source_operation
                .complete_generation(&running.store)
                .unwrap();
        }
        (run, attempt)
    }

    #[test]
    fn checkpoint_admission_rechecks_transcript_snapshot_and_revision() {
        let running = running_run();
        let stale_snapshot = running
            .store
            .context_transcript_snapshot(running.run)
            .unwrap();
        running
            .store
            .commit_transcript(
                CommandId::new(),
                running.run,
                ArtifactRef {
                    path: ProjectRelativePath::new("transcript/one.json").unwrap(),
                    content_hash: ContentHash::sha256(b"transcript one"),
                    media_type: Some("application/json".to_owned()),
                },
                1,
                running.fence,
                &running.operation.as_ref(),
            )
            .unwrap();

        let stale_result =
            admit_checkpoint(&running, admission_input(&running, 0, &stale_snapshot));
        assert!(
            matches!(stale_result, Err(StoreError::RevisionConflict)),
            "unexpected stale-snapshot admission result: {stale_result:?}"
        );

        let current_snapshot = running
            .store
            .context_transcript_snapshot(running.run)
            .unwrap();
        let admitted =
            admit_checkpoint(&running, admission_input(&running, 0, &current_snapshot)).unwrap();
        assert_eq!(admitted.revision, 1);
        assert_eq!(
            running
                .store
                .context_checkpoint_admissions(running.project, running.seat)
                .unwrap(),
            vec![admitted.clone()]
        );

        assert!(matches!(
            admit_checkpoint(&running, admission_input(&running, 0, &current_snapshot,)),
            Err(StoreError::RevisionConflict)
        ));
        assert!(matches!(
            admit_checkpoint(&running, admission_input(&running, 1, &current_snapshot)),
            Err(StoreError::RevisionConflict)
        ));

        let mut next = admission_input(&running, 1, &current_snapshot);
        next.expected_parent = Some(admitted.checkpoint_hash.clone());
        next.checkpoint_hash = ContentHash::sha256(b"next checkpoint");
        next.covered_message_count = 2;
        let second = admit_checkpoint(&running, next.clone()).unwrap();
        assert_eq!(second.revision, 2);
        assert!(matches!(
            admit_checkpoint(&running, next),
            Err(StoreError::RevisionConflict)
        ));
    }

    #[test]
    fn automatic_checkpoint_admission_emits_one_atomic_durable_divider() {
        let running = running_run();
        let snapshot = running
            .store
            .context_transcript_snapshot(running.run)
            .unwrap();
        let input = admission_input(&running, 0, &snapshot);
        let admitted = admit_checkpoint(&running, input.clone()).unwrap();
        let events = running
            .store
            .events_after(running.project, EventCursor::ZERO, 10_000)
            .unwrap();
        let admissions: Vec<_> = events
            .events
            .iter()
            .filter(|event| {
                matches!(
                    event.event,
                    DomainEvent::ContextCheckpointAutomaticallyAdmitted { .. }
                )
            })
            .collect();
        assert_eq!(admissions.len(), 1);
        let event = admissions[0];
        assert_eq!(event.aggregate, AggregateId::Seat(running.seat));
        assert_eq!(event.actor, Actor::System);
        assert_eq!(event.scope.project(), Some(running.project));
        assert!(matches!(
            &event.event,
            DomainEvent::ContextCheckpointAutomaticallyAdmitted {
                revision: 1,
                checkpoint_hash,
                parent_hash: None,
                source_run,
                source_attempt,
            } if checkpoint_hash == &admitted.checkpoint_hash
                && *source_run == running.run
                && *source_attempt == running.attempt
        ));

        let event_cursor = event.cursor;
        let event_occurred_at = event.occurred_at;

        assert!(matches!(
            admit_checkpoint(&running, input),
            Err(StoreError::RevisionConflict)
        ));
        let mut duplicate_hash = admission_input(&running, 1, &snapshot);
        duplicate_hash.expected_parent = Some(admitted.checkpoint_hash.clone());
        duplicate_hash.covered_message_count = 2;
        assert!(admit_checkpoint(&running, duplicate_hash).is_err());
        let events_after_retries = running
            .store
            .events_after(running.project, EventCursor::ZERO, 10_000)
            .unwrap();
        assert_eq!(
            events_after_retries
                .events
                .iter()
                .filter(|event| matches!(
                    event.event,
                    DomainEvent::ContextCheckpointAutomaticallyAdmitted { .. }
                ))
                .count(),
            1,
            "failed or replayed admissions must not append another divider"
        );

        let RunningRun {
            _directory: directory,
            operation,
            store,
            project,
            seat,
            ..
        } = running;
        drop(operation);
        drop(store);
        let reopened = Store::open(directory.path().join("hull.sqlite3")).unwrap();
        let dividers = reopened.context_checkpoint_dividers(project, seat).unwrap();
        assert_eq!(dividers.len(), 1);
        assert_eq!(dividers[0].project, project);
        assert_eq!(dividers[0].seat, seat);
        assert_eq!(dividers[0].revision, admitted.revision);
        assert_eq!(dividers[0].checkpoint_hash, admitted.checkpoint_hash);
        assert_eq!(dividers[0].cursor, event_cursor);
        assert_eq!(dividers[0].occurred_at, event_occurred_at);
        assert_eq!(dividers[0].kind, ContextCheckpointDividerKind::Automatic);
        assert!(!dividers[0].invalidated);
    }

    #[test]
    fn checkpoint_divider_read_is_scoped_to_the_requested_project_and_seat() {
        let running = running_run();
        let other_seat = SeatId::new();
        running
            .store
            .create_seat(
                CommandId::new(),
                running.project,
                other_seat,
                "Other checkpoint seat",
                "worker",
            )
            .unwrap();

        assert_eq!(
            running
                .store
                .context_checkpoint_dividers(running.project, other_seat)
                .unwrap(),
            Vec::new()
        );
        assert!(matches!(
            running
                .store
                .context_checkpoint_dividers(ProjectId::new(), running.seat),
            Err(StoreError::SeatNotFound)
        ));
    }

    #[test]
    fn abandoned_checkpoint_call_keeps_recovery_closed_until_its_store_use_drains() {
        let running = running_run();
        let snapshot = running
            .store
            .context_transcript_snapshot(running.run)
            .unwrap();
        let input = admission_input(&running, 0, &snapshot);
        let operation = running.operation;
        let operation_ref = operation.as_ref();
        let store = running.store.clone();
        let project = running.project;
        let (entered_tx, entered_rx) = mpsc::channel();
        let (resume_tx, resume_rx) = mpsc::channel();
        let _reset = checkpoint_operation_pause::arm(project, entered_tx, resume_rx);
        let worker_store = store.clone();
        let worker = std::thread::spawn(move || {
            worker_store.admit_context_checkpoint(input, &operation_ref)
        });
        entered_rx
            .recv_timeout(Duration::from_secs(5))
            .expect("checkpoint call pauses after acquiring its counted use");
        drop(operation);
        assert!(matches!(
            store.begin_project_recovery(project),
            Err(StoreError::RecoveryBlocked)
        ));
        resume_tx.send(()).unwrap();
        assert_eq!(worker.join().unwrap().unwrap().revision, 1);
        let recovery = match store.begin_project_recovery(project).unwrap() {
            crate::RecoveryStart::Lease(recovery) => recovery,
            crate::RecoveryStart::AlreadyReady => panic!("abandoned operation must stay closed"),
        };
        drop(recovery);
        assert!(matches!(
            store.begin_project_operation(project),
            Err(StoreError::RecoveryRequired)
        ));
    }

    #[test]
    fn checkpoint_frontier_rejects_either_incomparable_parent_metric() {
        assert!(!checkpoint_frontier_advances(10, 4, 9, 5));
        assert!(!checkpoint_frontier_advances(10, 5, 11, 4));
        assert!(!checkpoint_frontier_advances(10, 5, 10, 5));
        assert!(checkpoint_frontier_advances(10, 4, 10, 5));
        assert!(checkpoint_frontier_advances(10, 4, 11, 4));
    }

    #[test]
    fn invalidating_checkpoint_commits_event_receipt_and_descendant_tombstones_once() {
        let running = running_run();
        let snapshot = running
            .store
            .context_transcript_snapshot(running.run)
            .unwrap();
        let first = admit_checkpoint(&running, admission_input(&running, 0, &snapshot)).unwrap();
        let mut second_input = admission_input(&running, 1, &snapshot);
        second_input.expected_parent = Some(first.checkpoint_hash.clone());
        second_input.checkpoint_hash = ContentHash::sha256(b"second summary");
        second_input.covered_message_count = 2;
        let second = admit_checkpoint(&running, second_input).unwrap();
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

        assert_eq!(receipt.invalidated_revisions, vec![1, 2]);
        assert_eq!(
            running
                .store
                .context_checkpoint_admissions(running.project, running.seat)
                .unwrap(),
            Vec::new()
        );
        let dividers = running
            .store
            .context_checkpoint_dividers(running.project, running.seat)
            .unwrap();
        assert_eq!(dividers.len(), 2);
        assert!(dividers.iter().all(|divider| divider.invalidated));
        assert!(dividers[0].cursor < dividers[1].cursor);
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
    fn checkpoint_admission_rejects_a_different_run_under_the_same_project_permit() {
        let running = running_run();
        let snapshot = running
            .store
            .context_transcript_snapshot(running.run)
            .unwrap();
        let (other_run, other_attempt) = source_run_with_state(
            &running,
            running.project,
            running.seat,
            AttemptState::Completed,
            RunState::Completed,
        );
        let mut input = admission_input(&running, 0, &snapshot);
        input.authority_run = other_run;
        input.authority_attempt = other_attempt;

        assert!(matches!(
            admit_checkpoint(&running, input),
            Err(StoreError::InvalidOperationPermit)
        ));
    }

    #[test]
    fn checkpoint_invalidation_replay_validates_authority_run_project_first() {
        let running = running_run();
        let snapshot = running
            .store
            .context_transcript_snapshot(running.run)
            .unwrap();
        let admitted = admit_checkpoint(&running, admission_input(&running, 0, &snapshot)).unwrap();
        let input = invalidation_input(
            &running,
            admitted.revision,
            Some(admitted.checkpoint_hash.clone()),
            admitted.revision,
            admitted.checkpoint_hash,
            CommandId::new(),
        );
        let receipt = invalidate_checkpoint(&running, &input).unwrap();

        let same_project_seat = running.seat;
        let (same_project_run, same_project_attempt) = source_run_with_state(
            &running,
            running.project,
            same_project_seat,
            AttemptState::Completed,
            RunState::Completed,
        );
        let mut same_project_authority = input.clone();
        same_project_authority.authority_run = same_project_run;
        same_project_authority.authority_attempt = same_project_attempt;

        assert!(matches!(
            invalidate_checkpoint(&running, &same_project_authority),
            Err(StoreError::InvalidOperationPermit)
        ));
        assert_eq!(
            invalidate_checkpoint(&running, &input).unwrap(),
            receipt,
            "failed same-project run replay must leave the original receipt intact"
        );

        let foreign_project = ProjectId::new();
        let foreign_seat = SeatId::new();
        running
            .store
            .create_project(CommandId::new(), foreign_project, "Foreign project")
            .unwrap();
        running
            .store
            .create_seat(
                CommandId::new(),
                foreign_project,
                foreign_seat,
                "Foreign seat",
                "worker",
            )
            .unwrap();
        let (foreign_run, foreign_attempt) =
            terminal_source_run(&running, foreign_project, foreign_seat);
        let mut foreign_authority = input.clone();
        foreign_authority.authority_run = foreign_run;
        foreign_authority.authority_attempt = foreign_attempt;

        assert!(matches!(
            invalidate_checkpoint(&running, &foreign_authority),
            Err(StoreError::InvalidOperationPermit)
        ));
        assert_eq!(
            invalidate_checkpoint(&running, &input).unwrap(),
            receipt,
            "failed foreign-scope replay must leave the original receipt intact"
        );
    }

    #[test]
    fn invalidation_rejects_stale_tip_and_admission_after_invalidation_uses_new_root() {
        let running = running_run();
        let snapshot = running
            .store
            .context_transcript_snapshot(running.run)
            .unwrap();
        let first = admit_checkpoint(&running, admission_input(&running, 0, &snapshot)).unwrap();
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
        let mut fresh = admission_input(&running, 1, &snapshot);
        fresh.expected_parent = None;
        fresh.checkpoint_hash = ContentHash::sha256(b"replacement root");
        fresh.covered_message_count = 1;
        let replacement = admit_checkpoint(&running, fresh).unwrap();
        assert_eq!(replacement.revision, 2);
        assert_eq!(replacement.parent_hash, None);
        assert_eq!(
            running
                .store
                .context_checkpoint_admissions(running.project, running.seat)
                .unwrap(),
            vec![replacement]
        );
    }

    #[test]
    fn checkpoint_admission_separates_authority_from_same_seat_source_history() {
        let running = running_run();
        let (source_run, source_attempt) =
            terminal_source_run(&running, running.project, running.seat);
        let snapshot = running
            .store
            .context_transcript_snapshot(source_run)
            .unwrap();
        let mut input = admission_input(&running, 0, &snapshot);
        input.source_run = source_run;
        input.source_attempt = source_attempt;

        let admitted = admit_checkpoint(&running, input).unwrap();

        assert_eq!(admitted.authority_run, running.run);
        assert_eq!(admitted.authority_attempt, running.attempt);
        assert_eq!(admitted.source_run, source_run);
        assert_eq!(admitted.source_attempt, source_attempt);
    }

    #[test]
    fn checkpoint_admission_rejects_non_completed_distinct_source_history() {
        let running = running_run();
        for (attempt_state, run_state) in [
            (AttemptState::Interrupted, RunState::Interrupted),
            (AttemptState::Cancelled, RunState::Cancelled),
            (AttemptState::Failed, RunState::Failed),
            (AttemptState::Failed, RunState::Uncertain),
        ] {
            let (source_run, source_attempt) = source_run_with_state(
                &running,
                running.project,
                running.seat,
                attempt_state,
                run_state,
            );
            let snapshot = running
                .store
                .context_transcript_snapshot(source_run)
                .unwrap();
            let mut input = admission_input(&running, 0, &snapshot);
            input.source_run = source_run;
            input.source_attempt = source_attempt;

            assert!(matches!(
                admit_checkpoint(&running, input),
                Err(StoreError::InvalidTransition)
            ));
        }
    }

    #[test]
    fn checkpoint_admission_rejects_source_history_owned_by_another_seat() {
        let running = running_run();
        let other_seat = SeatId::new();
        running
            .store
            .create_seat(
                CommandId::new(),
                running.project,
                other_seat,
                "Other seat",
                "worker",
            )
            .unwrap();
        let (source_run, source_attempt) =
            terminal_source_run(&running, running.project, other_seat);
        let snapshot = running
            .store
            .context_transcript_snapshot(source_run)
            .unwrap();
        let mut input = admission_input(&running, 0, &snapshot);
        input.source_run = source_run;
        input.source_attempt = source_attempt;

        assert!(matches!(
            admit_checkpoint(&running, input),
            Err(StoreError::InvalidTransition)
        ));
    }

    #[test]
    fn checkpoint_admission_rejects_source_history_from_another_project() {
        let running = running_run();
        let other_project = ProjectId::new();
        let other_seat = SeatId::new();
        running
            .store
            .create_project(CommandId::new(), other_project, "Other project")
            .unwrap();
        running
            .store
            .create_seat(
                CommandId::new(),
                other_project,
                other_seat,
                "Other project seat",
                "worker",
            )
            .unwrap();
        let (source_run, source_attempt) = terminal_source_run(&running, other_project, other_seat);
        let snapshot = running
            .store
            .context_transcript_snapshot(source_run)
            .unwrap();
        let mut input = admission_input(&running, 0, &snapshot);
        input.source_run = source_run;
        input.source_attempt = source_attempt;

        assert!(matches!(
            admit_checkpoint(&running, input),
            Err(StoreError::InvalidTransition)
        ));
    }

    #[test]
    fn checkpoint_admission_rejects_cancelled_authority_attempt() {
        let running = running_run();
        let snapshot = running
            .store
            .context_transcript_snapshot(running.run)
            .unwrap();
        let input = admission_input(&running, 0, &snapshot);
        running
            .store
            .cancel_run_attempt(
                CommandId::new(),
                running.run,
                running.attempt,
                running.fence,
                &running.operation.as_ref(),
            )
            .unwrap();

        assert!(matches!(
            admit_checkpoint(&running, input),
            Err(StoreError::InvalidTransition)
        ));
    }

    #[test]
    fn checkpoint_admission_rejects_superseded_authority_fence() {
        let running = running_run();
        let snapshot = running
            .store
            .context_transcript_snapshot(running.run)
            .unwrap();
        let input = admission_input(&running, 0, &snapshot);
        {
            let connection = running.store.inner.connection.lock().unwrap();
            connection
                .execute(
                    "UPDATE owner_leases SET expires_at=?1 WHERE seat_id=?2",
                    rusqlite::params![chrono::Utc::now().to_rfc3339(), running.seat.to_string()],
                )
                .unwrap();
        }
        let replacement_operation = running
            .store
            .begin_project_operation(running.project)
            .unwrap();
        let replacement_operation_ref = replacement_operation.as_ref();
        running
            .store
            .acquire_owner(
                running.seat,
                "replacement-owner",
                Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(5)),
                &replacement_operation_ref,
            )
            .unwrap();
        replacement_operation
            .complete_without_generation(&running.store)
            .unwrap();

        assert!(matches!(
            admit_checkpoint(&running, input),
            Err(StoreError::StaleFence)
        ));
    }

    #[test]
    fn schema_26_checkpoint_migration_preserves_rows_and_backfills_authority() {
        let running = running_run();
        let snapshot = running
            .store
            .context_transcript_snapshot(running.run)
            .unwrap();
        let admitted = admit_checkpoint(&running, admission_input(&running, 0, &snapshot)).unwrap();

        let mut connection = running.store.inner.connection.lock().unwrap();
        connection
            .execute_batch(
                "PRAGMA foreign_keys=OFF;
                 BEGIN IMMEDIATE;
                 DROP TABLE context_compaction_checkpoint_invalidations;
                 CREATE TABLE context_compaction_checkpoints_legacy(
                     project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
                     seat_id TEXT NOT NULL,
                     revision INTEGER NOT NULL CHECK(revision > 0),
                     checkpoint_hash TEXT NOT NULL,
                     parent_hash TEXT,
                     source_run TEXT NOT NULL,
                     source_attempt TEXT NOT NULL,
                     source_high_water INTEGER CHECK(source_high_water IS NULL OR source_high_water >= 0),
                     source_transcript_fingerprint TEXT NOT NULL,
                     covered_message_count INTEGER NOT NULL CHECK(covered_message_count >= 0),
                     covered_through TEXT,
                     source_prefix_hash TEXT NOT NULL,
                     owner_generation INTEGER NOT NULL CHECK(owner_generation > 0),
                     format_version INTEGER NOT NULL CHECK(format_version > 0),
                     summary_version INTEGER NOT NULL CHECK(summary_version > 0),
                     PRIMARY KEY(project_id,seat_id,revision),
                     UNIQUE(project_id,seat_id,checkpoint_hash),
                     FOREIGN KEY(source_run,source_attempt) REFERENCES attempts(run_id,attempt_id),
                     FOREIGN KEY(project_id,seat_id,parent_hash)
                         REFERENCES context_compaction_checkpoints_legacy(project_id,seat_id,checkpoint_hash)
                 );
                 INSERT INTO context_compaction_checkpoints_legacy(
                     project_id,seat_id,revision,checkpoint_hash,parent_hash,source_run,
                     source_attempt,source_high_water,source_transcript_fingerprint,
                     covered_message_count,covered_through,source_prefix_hash,
                     owner_generation,format_version,summary_version
                 )
                 SELECT project_id,seat_id,revision,checkpoint_hash,parent_hash,source_run,
                        source_attempt,source_high_water,source_transcript_fingerprint,
                        covered_message_count,covered_through,source_prefix_hash,
                        owner_generation,format_version,summary_version
                   FROM context_compaction_checkpoints;
                 DROP TABLE context_compaction_checkpoints;
                 ALTER TABLE context_compaction_checkpoints_legacy
                     RENAME TO context_compaction_checkpoints;
                 PRAGMA user_version=26;
                 COMMIT;
                 PRAGMA foreign_keys=ON;",
            )
            .unwrap();
        super::migrate(&mut connection).unwrap();
        let version: i64 = connection
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .unwrap();
        assert_eq!(version, 28);
        let invalidation_table: bool = connection
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master
                 WHERE type='table' AND name='context_compaction_checkpoint_invalidations')",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(invalidation_table);
        let violations: bool = connection
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM pragma_foreign_key_check)",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(!violations);
        drop(connection);

        let migrated = running
            .store
            .context_checkpoint_admissions(running.project, running.seat)
            .unwrap();
        assert_eq!(migrated.len(), 1);
        assert_eq!(migrated[0].checkpoint_hash, admitted.checkpoint_hash);
        assert_eq!(migrated[0].authority_run, admitted.source_run);
        assert_eq!(migrated[0].authority_attempt, admitted.source_attempt);
    }
}
