use super::{
    Actor, AggregateId, AttemptId, AttemptState, CommandId, DomainEvent, Message, RunContext,
    RunId, RunState, SeatId, Store, StoreError, Timestamp, TranscriptRecord, append_event,
    load_run_context, next_aggregate_version, run_state_text,
};
use hull_core::{ContentBlock, Role};
use rusqlite::{OptionalExtension, Transaction, TransactionBehavior, params};

impl Store {
    /// Appends a message to a run attempt and emits its transcript event atomically.
    /// Ordinary messages require a running attempt. A covered-up-to summary may also be appended
    /// to a completed attempt for manual compaction. Tool results may arrive after cancellation.
    /// Store assigns the next sequence and event identity.
    ///
    /// # Errors
    /// Returns `RunNotFound` for a missing run, `AttemptNotFound` for a missing attempt,
    /// `WrongOwner` when the run owner does not match the run context, or a persistence error.
    pub fn append_transcript(
        &self,
        run: RunId,
        attempt: AttemptId,
        message: Message,
    ) -> Result<(), StoreError> {
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let context = load_run_context(&transaction, run)?;
            validate_transcript_attempt(
                &transaction,
                run,
                attempt,
                context.owner,
                message.covered_up_to().is_some(),
                message.role() == Role::Tool
                    && !message.content().is_empty()
                    && message
                        .content()
                        .iter()
                        .all(|block| matches!(block, ContentBlock::ToolResult(_))),
            )?;
            insert_transcript(&transaction, &context, attempt, message)?;
            transaction.commit()?;
            Ok(())
        })
    }

    /// Returns committed messages in transcript sequence order.
    ///
    /// # Errors
    /// Returns a database or serialization error if persisted rows cannot be read.
    pub fn transcripts_for_run(&self, run: RunId) -> Result<Vec<TranscriptRecord>, StoreError> {
        self.with_connection(|connection| {
            let mut statement = connection.prepare(
                "SELECT sequence,message_json FROM transcripts WHERE run_id=?1 ORDER BY sequence",
            )?;
            statement
                .query_map([run.to_string()], |row| {
                    Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
                })?
                .map(|row| {
                    let (sequence, message) = row?;
                    Ok(TranscriptRecord {
                        run,
                        sequence: u64::try_from(sequence).map_err(|source| {
                            StoreError::caused(StoreError::MalformedRecord, source)
                        })?,
                        message: serde_json::from_str(&message)?,
                        committed_at: None,
                    })
                })
                .collect()
        })
    }
}

/// Appends one message at the next sequence and emits its transcript event. Callers validate.
pub(crate) fn insert_transcript(
    transaction: &Transaction<'_>,
    context: &RunContext,
    attempt: AttemptId,
    message: Message,
) -> Result<(), StoreError> {
    let run = context.run;
    let sequence: Option<i64> = transaction.query_row(
        "SELECT MAX(sequence) FROM transcripts WHERE run_id=?1",
        [run.to_string()],
        |row| row.get(0),
    )?;
    let sequence = sequence
        .map_or(Some(0), |sequence| sequence.checked_add(1))
        .ok_or(StoreError::LimitExceeded)?;
    let sequence_u64 = u64::try_from(sequence)
        .map_err(|source| StoreError::caused(StoreError::LimitExceeded, source))?;
    transaction.execute(
        "INSERT INTO transcripts(run_id,sequence,attempt_id,message_json) VALUES(?1,?2,?3,?4)",
        params![
            run.to_string(),
            sequence,
            attempt.to_string(),
            serde_json::to_string(&message)?,
        ],
    )?;
    append_event(
        transaction,
        &context.scope,
        AggregateId::Run(run),
        next_aggregate_version(transaction, "run", &run.to_string())?,
        CommandId::new(),
        Actor::Seat(context.owner),
        DomainEvent::TranscriptCommitted {
            run,
            message,
            sequence: sequence_u64,
        },
    )?;
    Ok(())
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

pub(crate) fn validate_transcript_attempt(
    transaction: &Transaction<'_>,
    run: RunId,
    attempt: AttemptId,
    owner: SeatId,
    is_compaction_summary: bool,
    is_tool_result: bool,
) -> Result<(), StoreError> {
    let row: Option<(String, String, Option<String>)> = transaction
        .query_row(
            "SELECT r.state,r.owner_seat,a.state
               FROM runs r
               LEFT JOIN attempts a ON a.run_id=r.id AND a.attempt_id=?2
              WHERE r.id=?1",
            params![run.to_string(), attempt.to_string()],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?;
    let Some((run_state, run_owner, attempt_state)) = row else {
        return Err(StoreError::RunNotFound);
    };
    let Some(attempt_state) = attempt_state else {
        return Err(StoreError::AttemptNotFound);
    };
    if super::parse_id::<SeatId>(&run_owner)? != owner {
        return Err(StoreError::WrongOwner);
    }
    let running = run_state == run_state_text(RunState::Running)
        && attempt_state == super::attempt_state_text(AttemptState::Running);
    let completed_summary = is_compaction_summary
        && run_state == run_state_text(RunState::Completed)
        && attempt_state == super::attempt_state_text(AttemptState::Completed);
    let cancelled_result = is_tool_result
        && run_state == run_state_text(RunState::Cancelled)
        && attempt_state == super::attempt_state_text(AttemptState::Cancelled);
    if !running && !completed_summary && !cancelled_result {
        return Err(StoreError::InvalidTransition);
    }
    Ok(())
}
