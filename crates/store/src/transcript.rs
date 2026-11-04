use super::{
    Actor, AggregateId, ArtifactRef, CommandId, CommitReceipt, DomainEvent, OwnerFence, RunContext,
    RunId, Store, StoreError, TranscriptRecord, append_event, load_run_context,
    next_aggregate_version, payload_hash, replay_receipt, save_receipt,
};
use hull_core::Timestamp;
use rusqlite::{OptionalExtension, Transaction, TransactionBehavior, params};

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
                    })
                })
                .collect::<Result<Vec<_>, StoreError>>()?;
            Ok(records)
        })
    }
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
