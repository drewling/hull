use super::{
    AttemptId, CommandId, DomainEvent, Message, RunContext, RunId, RunRecord, RunState, Store,
    StoreError, Timestamp, TranscriptRecord, append_run_event, load_run,
};
use hull_core::{ContentBlock, Role};
use rusqlite::{Transaction, TransactionBehavior, params};

impl Store {
    /// Appends a message to a run attempt and emits its transcript event atomically.
    /// Ordinary messages require a running attempt. A covered-up-to summary may also be appended
    /// to a completed attempt for manual compaction. Received assistant text and tool results may
    /// arrive after cancellation.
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
            let record = load_run(&transaction, run)?;
            validate_transcript_attempt(
                &record,
                attempt,
                message.covered_up_to().is_some(),
                !message.content().is_empty()
                    && match message.role() {
                        Role::Tool => message
                            .content()
                            .iter()
                            .all(|block| matches!(block, ContentBlock::ToolResult(_))),
                        Role::Assistant => message
                            .content()
                            .iter()
                            .all(|block| matches!(block, ContentBlock::Text { .. })),
                        _ => false,
                    },
            )?;
            insert_transcript(&transaction, &record.context, attempt, message)?;
            transaction.commit()?;
            Ok(())
        })
    }

    /// Returns committed messages in transcript sequence order.
    ///
    /// # Errors
    /// Returns a database or serialization error if persisted rows cannot be read.
    pub fn transcripts_for_run(&self, run: RunId) -> Result<Vec<TranscriptRecord>, StoreError> {
        self.with_connection(|connection| load_transcripts(connection, run, 0))
    }
}

/// Reads a run's messages with `id >= from_id`, in sequence order.
pub(crate) fn load_transcripts(
    connection: &rusqlite::Connection,
    run: RunId,
    from_id: i64,
) -> Result<Vec<TranscriptRecord>, StoreError> {
    let mut statement = connection.prepare(
        "SELECT sequence,message_json,created_at FROM transcripts
          WHERE run_id=?1 AND id>=?2 ORDER BY sequence",
    )?;
    statement
        .query_map(params![run.to_string(), from_id], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
            ))
        })?
        .map(|row| {
            let (sequence, message, created_at) = row?;
            Ok(TranscriptRecord {
                run,
                sequence: u64::try_from(sequence)
                    .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
                message: serde_json::from_str(&message)?,
                committed_at: Some(crate::parse_timestamp(&created_at)?),
            })
        })
        .collect()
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
        "INSERT INTO transcripts(run_id,sequence,attempt,created_at,message_json)
         VALUES(?1,?2,?3,?4,?5)",
        params![
            run.to_string(),
            sequence,
            attempt.get(),
            crate::seat_view::timestamp_text(Timestamp::now()),
            serde_json::to_string(&message)?,
        ],
    )?;
    append_run_event(
        transaction,
        context,
        CommandId::new(),
        DomainEvent::TranscriptCommitted {
            run,
            message,
            sequence: sequence_u64,
        },
    )?;
    Ok(())
}
fn validate_transcript_attempt(
    record: &RunRecord,
    attempt: AttemptId,
    is_compaction_summary: bool,
    is_received_content: bool,
) -> Result<(), StoreError> {
    if attempt > record.attempt {
        return Err(StoreError::AttemptNotFound);
    }
    let allowed = match record.state {
        RunState::Running => attempt == record.attempt,
        RunState::Completed => is_compaction_summary && attempt == record.attempt,
        RunState::Cancelled => is_received_content && attempt == record.attempt,
        _ => false,
    };
    if allowed {
        Ok(())
    } else {
        Err(StoreError::InvalidTransition)
    }
}
