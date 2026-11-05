use super::{
    Actor, AggregateId, ArtifactRef, CommandId, CommitReceipt, DomainEvent, OwnerFence, RunContext,
    RunId, Store, StoreError, TranscriptRecord, append_event, load_run_context,
    next_aggregate_version, payload_hash, replay_receipt, save_receipt,
};
use hull_core::Timestamp;
use rusqlite::{OptionalExtension, Transaction, TransactionBehavior, params};

/// Atomic request to append a manual summary to a completed source transcript.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CommitManualCompactionSummaryInput {
    pub command_id: CommandId,
    pub run: RunId,
    pub attempt: hull_core::AttemptId,
    pub artifact: ArtifactRef,
    pub sequence: u64,
    pub current_owner: OwnerFence,
    pub source_owner: OwnerFence,
    pub expected_source: super::ContextTranscriptSnapshot,
}

impl Store {
    /// Durably records an artifact reference and its transcript event after the caller has
    /// written and verified the artifact bytes.
    ///
    /// Commits are allowed with the immutable original run fence or a fence recorded for an
    /// attempt. This preserves late terminal commits while allowing retries to use a fresh owner
    /// generation. This method does not verify filesystem bytes.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::CommandPayloadConflict`] if a command or run/sequence identifies a
    /// different artifact, [`StoreError::WrongOwner`] for a mismatched fence, or a database error.
    pub fn commit_transcript(
        &self,
        command_id: CommandId,
        run: RunId,
        artifact: ArtifactRef,
        sequence: u64,
        fence: OwnerFence,
    ) -> Result<CommitReceipt, StoreError> {
        self.commit_transcript_inner(command_id, run, artifact, sequence, fence, false)
    }

    /// Commits a transcript artifact only while the exact owner generation is still active.
    /// Unlike ordinary transcript commits, this is intended for state that changes the prompt
    /// used by the current generation and must not be written after ownership changes.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::StaleFence`] if the exact owner generation is no longer active,
    /// [`StoreError::WrongOwner`] for a mismatched run fence, or a database error.
    pub fn commit_transcript_for_current_owner(
        &self,
        command_id: CommandId,
        run: RunId,
        artifact: ArtifactRef,
        sequence: u64,
        fence: OwnerFence,
    ) -> Result<CommitReceipt, StoreError> {
        self.commit_transcript_inner(command_id, run, artifact, sequence, fence, true)
    }

    /// Commits a manual compaction summary to a completed run while the compactor's current
    /// owner lease is still active. The source fence authorizes the historical run attempt;
    /// the current fence prevents a superseded compactor from saving its result.
    ///
    /// # Errors
    /// Returns a stale-fence error if the compactor no longer owns the seat, an ownership error
    /// if the source fence does not authorize the run, a revision conflict if the transcript
    /// changed since it was summarized, or a persistence error.
    pub fn commit_manual_compaction_summary(
        &self,
        input: CommitManualCompactionSummaryInput,
    ) -> Result<CommitReceipt, StoreError> {
        if input.current_owner.seat != input.source_owner.seat {
            return Err(StoreError::WrongOwner);
        }
        let hash = payload_hash(
            "commit_manual_compaction_summary",
            &(
                input.run,
                input.attempt,
                &input.artifact,
                input.sequence,
                input.current_owner,
                input.source_owner,
                input.expected_source.high_water,
                &input.expected_source.fingerprint,
            ),
        )?;
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let context = load_run_context(&transaction, input.run)?;
            if let Some(receipt) = replay_receipt(&transaction, input.command_id, &hash)? {
                return Ok(receipt);
            }
            validate_manual_compaction_source(&transaction, &input, &context)?;
            let sequence_sql = i64::try_from(input.sequence)
                .map_err(|source| StoreError::caused(StoreError::LimitExceeded, source))?;
            transaction.execute(
                "INSERT INTO transcripts(run_id,sequence,artifact_json) VALUES(?1,?2,?3)",
                params![
                    input.run.to_string(),
                    sequence_sql,
                    serde_json::to_string(&input.artifact)?
                ],
            )?;
            let cursor = append_event(
                &transaction,
                &context.scope,
                AggregateId::Run(input.run),
                next_aggregate_version(&transaction, "run", &input.run.to_string())?,
                input.command_id,
                Actor::Seat(input.current_owner.seat),
                DomainEvent::TranscriptCommitted {
                    run: input.run,
                    artifact: input.artifact,
                    sequence: input.sequence,
                },
            )?;
            let receipt = CommitReceipt {
                command_id: input.command_id,
                first_cursor: Some(cursor),
                last_cursor: Some(cursor),
                task: Some(context.task),
                queue_item: None,
            };
            save_receipt(&transaction, &hash, &receipt)?;
            transaction.commit()?;
            Ok(receipt)
        })
    }

    fn commit_transcript_inner(
        &self,
        command_id: CommandId,
        run: RunId,
        artifact: ArtifactRef,
        sequence: u64,
        fence: OwnerFence,
        require_current_owner: bool,
    ) -> Result<CommitReceipt, StoreError> {
        let payload_hash = payload_hash("commit_transcript", &(run, &artifact, sequence, fence))?;
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let context = load_run_context(&transaction, run)?;
            if let Some(receipt) = replay_receipt(&transaction, command_id, &payload_hash)? {
                return Ok(receipt);
            }
            if require_current_owner {
                let now = Timestamp::from_utc(chrono::Utc::now());
                validate_current_owner(&transaction, fence, now)?;
            }
            validate_transcript_fence(&transaction, run, fence, &context)?;
            let sequence_sql = i64::try_from(sequence)
                .map_err(|source| StoreError::caused(StoreError::LimitExceeded, source))?;
            let existing: Option<String> = transaction
                .query_row(
                    "SELECT artifact_json FROM transcripts WHERE run_id=?1 AND sequence=?2",
                    params![run.to_string(), sequence_sql],
                    |row| row.get(0),
                )
                .optional()?;
            if let Some(existing) = existing {
                let existing: ArtifactRef = serde_json::from_str(&existing)?;
                if existing != artifact {
                    return Err(StoreError::CommandPayloadConflict);
                }
                let receipt = CommitReceipt {
                    command_id,
                    first_cursor: None,
                    last_cursor: None,
                    task: Some(context.task),
                    queue_item: None,
                };
                save_receipt(&transaction, &payload_hash, &receipt)?;
                transaction.commit()?;
                return Ok(receipt);
            }
            transaction.execute(
                "INSERT INTO transcripts(run_id,sequence,artifact_json) VALUES(?1,?2,?3)",
                params![
                    run.to_string(),
                    sequence_sql,
                    serde_json::to_string(&artifact)?
                ],
            )?;
            let cursor = append_event(
                &transaction,
                &context.scope,
                AggregateId::Run(run),
                next_aggregate_version(&transaction, "run", &run.to_string())?,
                command_id,
                Actor::Seat(fence.seat),
                DomainEvent::TranscriptCommitted {
                    run,
                    artifact,
                    sequence,
                },
            )?;
            let receipt = CommitReceipt {
                command_id,
                first_cursor: Some(cursor),
                last_cursor: Some(cursor),
                task: Some(context.task),
                queue_item: None,
            };
            save_receipt(&transaction, &payload_hash, &receipt)?;
            transaction.commit()?;
            Ok(receipt)
        })
    }

    /// Returns committed artifact references in transcript sequence order.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::RunNotFound`] for an unknown run, or a database/serialization error.
    pub fn transcripts_for_run(&self, run: RunId) -> Result<Vec<TranscriptRecord>, StoreError> {
        self.with_connection(|connection| {
            let mut statement = connection.prepare(
                "SELECT sequence,artifact_json FROM transcripts WHERE run_id=?1 ORDER BY sequence",
            )?;
            let records = statement
                .query_map([run.to_string()], |row| {
                    Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
                })?
                .map(|row| {
                    let (sequence, artifact) = row?;
                    let sequence = u64::try_from(sequence).map_err(|source| {
                        StoreError::caused(StoreError::MalformedRecord, source)
                    })?;
                    Ok(TranscriptRecord {
                        run,
                        sequence,
                        artifact: serde_json::from_str(&artifact)?,
                        committed_at: None,
                    })
                })
                .collect::<Result<Vec<_>, StoreError>>()?;
            Ok(records)
        })
    }
}

pub(crate) fn parse_transcript_committed_at(
    value: Option<String>,
) -> Result<Option<Timestamp>, StoreError> {
    value
        .map(|value| {
            chrono::DateTime::parse_from_rfc3339(&value)
                .map(|timestamp| Timestamp::from_utc(timestamp.with_timezone(&chrono::Utc)))
                .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))
        })
        .transpose()
}

fn validate_manual_compaction_source(
    transaction: &Transaction<'_>,
    input: &CommitManualCompactionSummaryInput,
    context: &RunContext,
) -> Result<(), StoreError> {
    validate_current_owner(
        transaction,
        input.current_owner,
        Timestamp::from_utc(chrono::Utc::now()),
    )?;
    validate_transcript_fence(transaction, input.run, input.source_owner, context)?;
    let completed_source: bool = transaction.query_row(
        "SELECT EXISTS(
            SELECT 1 FROM runs r JOIN attempts a ON a.run_id=r.id
             WHERE r.id=?1 AND r.state='completed'
               AND a.attempt_id=?2 AND a.state='completed'
               AND a.owner_seat=?3 AND a.owner_generation=?4
        )",
        params![
            input.run.to_string(),
            input.attempt.to_string(),
            input.source_owner.seat.to_string(),
            i64::try_from(input.source_owner.generation.get())
                .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
        ],
        |row| row.get(0),
    )?;
    if !completed_source {
        return Err(StoreError::InvalidTransition);
    }
    let (_, source) = super::context_compaction::load_transcript_source(transaction, input.run)?;
    if source != input.expected_source
        || input.sequence
            != input
                .expected_source
                .high_water
                .map_or(Some(0), |high_water| high_water.checked_add(1))
                .ok_or(StoreError::LimitExceeded)?
    {
        return Err(StoreError::RevisionConflict);
    }
    Ok(())
}

fn validate_current_owner(
    transaction: &Transaction<'_>,
    fence: OwnerFence,
    now: Timestamp,
) -> Result<(), StoreError> {
    let row: Option<(i64, String)> = transaction
        .query_row(
            "SELECT generation,expires_at FROM owner_leases WHERE seat_id=?1",
            [fence.seat.to_string()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    let Some((generation, expires_at)) = row else {
        return Err(StoreError::StaleFence);
    };
    let expires_at = super::parse_timestamp(&expires_at)?;
    if u64::try_from(generation)
        .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?
        != fence.generation.get()
        || expires_at.as_utc() <= now.as_utc()
    {
        return Err(StoreError::StaleFence);
    }
    Ok(())
}

fn validate_transcript_fence(
    transaction: &Transaction<'_>,
    run: RunId,
    fence: OwnerFence,
    context: &RunContext,
) -> Result<(), StoreError> {
    let owns_run = context.owner == fence;
    let owns_attempt: bool = transaction.query_row(
        "SELECT EXISTS(SELECT 1 FROM attempts WHERE run_id=?1 AND owner_seat=?2 AND owner_generation=?3)",
        params![
            run.to_string(),
            fence.seat.to_string(),
            i64::try_from(fence.generation.get()).map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
        ],
        |row| row.get(0),
    )?;
    if owns_run || owns_attempt {
        Ok(())
    } else {
        Err(StoreError::WrongOwner)
    }
}
