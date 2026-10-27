use super::recovery_gate::ProjectOperationRef;
use super::{
    Actor, AggregateId, ArtifactRef, CommandId, CommitReceipt, DomainEvent, OwnerFence, RunContext,
    RunId, Store, StoreError, TranscriptRecord, append_event, load_run_context,
    next_aggregate_version, payload_hash, replay_receipt, save_receipt,
};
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
        operation: &ProjectOperationRef,
    ) -> Result<CommitReceipt, StoreError> {
        let _operation_use = operation.enter_run(self, run)?;
        let payload_hash = payload_hash("commit_transcript", &(run, &artifact, sequence, fence))?;
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let context = load_run_context(&transaction, run)?;
            super::execution::validate_operation_run(&transaction, run, operation.project())?;
            if let Some(receipt) = replay_receipt(&transaction, command_id, &payload_hash)? {
                return Ok(receipt);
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

    /// Returns the latest committed transcript sequence for a run.
    ///
    /// Returns `None` when the run has no committed transcript messages.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::MalformedRecord`] for a negative sequence or a database error.
    pub fn latest_transcript_sequence(&self, run: RunId) -> Result<Option<u64>, StoreError> {
        self.with_connection(|connection| {
            let latest: Option<i64> = connection.query_row(
                "SELECT MAX(sequence) FROM transcripts WHERE run_id=?1",
                [run.to_string()],
                |row| row.get(0),
            )?;
            latest
                .map(|sequence| {
                    u64::try_from(sequence)
                        .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))
                })
                .transpose()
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
