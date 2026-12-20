use super::{
    AttemptId, Message, RunContext, RunId, RunRecord, RunState, Store, StoreError, Timestamp,
    TranscriptRecord, load_run,
};
use hull_core::{ContentBlock, Role};
use rusqlite::{Transaction, TransactionBehavior, params};

impl Store {
    /// Appends a message to a run attempt. Ordinary messages require a running attempt.
    /// A covered-up-to summary may also be appended to a finished attempt for manual compaction.
    /// Received assistant text, tool results and hook notes may arrive after cancellation.
    /// Store assigns the next sequence.
    ///
    /// # Errors
    /// Returns `RunNotFound` for a missing run, `InvalidTransition` for a missing attempt,
    /// `WrongOwner` when the run owner does not match the run context, or a persistence error.
    pub fn append_transcript(
        &self,
        run: RunId,
        attempt: AttemptId,
        message: &Message,
    ) -> Result<RunContext, StoreError> {
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let record = load_run(&transaction, run)?;
            validate_transcript_attempt(
                &record,
                attempt,
                message.covered_up_to().is_some(),
                !message.content().is_empty()
                    && message.content().iter().all(|block| {
                        matches!(
                            (message.role(), block),
                            (Role::Tool, ContentBlock::ToolResult(_))
                                | (Role::Assistant | Role::HookNote, ContentBlock::Text { .. })
                        )
                    }),
            )?;
            insert_transcript(&transaction, &record.context, attempt, message)?;
            if message.covered_up_to().is_some() {
                transaction.execute(
                    "UPDATE usage SET context_reading=0 WHERE seat_id=?1 AND context_reading=1",
                    [record.context.owner.to_string()],
                )?;
            }
            if message.covered_up_to().is_some() && record.state != RunState::Running {
                transaction.execute(
                    "UPDATE seats SET context_usage_after_run=?1 WHERE id=?2",
                    params![run.to_string(), record.context.owner.to_string()],
                )?;
            }
            transaction.commit()?;
            Ok(record.context)
        })
    }

    /// Returns committed messages in transcript sequence order.
    ///
    /// # Errors
    /// Returns a database or serialization error if persisted rows cannot be read.
    pub fn transcripts_for_run(&self, run: RunId) -> Result<Vec<TranscriptRecord>, StoreError> {
        self.with_connection(|connection| load_transcripts(connection, run, 0))
    }

    /// Decodes a run's committed messages one at a time, in sequence order, so a caller that needs
    /// only some of what they hold never keeps the whole history.
    ///
    /// # Errors
    /// Returns a database or serialization error if a persisted row cannot be read.
    pub fn visit_run_messages(
        &self,
        run: RunId,
        mut visit: impl FnMut(hull_core::Message),
    ) -> Result<(), StoreError> {
        self.with_connection(|connection| {
            let mut statement = connection.prepare(
                "SELECT message_json FROM transcripts
                  WHERE run_id=?1 AND NOT rewound ORDER BY sequence",
            )?;
            let mut rows = statement.query(params![run.to_string()])?;
            while let Some(row) = rows.next()? {
                visit(serde_json::from_str(&row.get::<_, String>(0)?)?);
            }
            Ok(())
        })
    }
}

/// Reads a run's messages with `id >= from_id`, in sequence order.
pub(crate) fn load_transcripts(
    connection: &rusqlite::Connection,
    run: RunId,
    from_id: i64,
) -> Result<Vec<TranscriptRecord>, StoreError> {
    decode_transcripts(
        run,
        capture_transcripts(connection, &run.to_string(), from_id)?,
    )
}

pub(crate) type RawTranscript = (i64, String, String);

pub(crate) fn capture_transcripts(
    connection: &rusqlite::Connection,
    run: &str,
    from_id: i64,
) -> Result<Vec<RawTranscript>, StoreError> {
    let mut statement = connection.prepare(
        "SELECT sequence,message_json,created_at FROM transcripts
          WHERE run_id=?1 AND NOT rewound AND id>=?2 ORDER BY sequence",
    )?;
    let rows = statement.query_map(params![run, from_id], |row| {
        Ok((row.get(0)?, row.get(1)?, row.get(2)?))
    })?;
    Ok(rows.collect::<Result<Vec<_>, _>>()?)
}

pub(crate) fn decode_transcripts(
    run: RunId,
    rows: Vec<RawTranscript>,
) -> Result<Vec<TranscriptRecord>, StoreError> {
    rows.into_iter()
        .map(|(sequence, message, created_at)| {
            Ok(TranscriptRecord {
                run,
                sequence: u64::try_from(sequence).map_err(|source| {
                    StoreError::caused(
                        StoreError::Persistence(crate::PersistenceError::MalformedRecord),
                        source,
                    )
                })?,
                message: serde_json::from_str(&message)?,
                committed_at: Some(crate::parse_timestamp(&created_at)?),
            })
        })
        .collect()
}

/// Appends one message at the next sequence. Callers validate.
pub(crate) fn insert_transcript(
    transaction: &Transaction<'_>,
    context: &RunContext,
    attempt: AttemptId,
    message: &Message,
) -> Result<(), StoreError> {
    let run = context.run;
    let sequence: Option<i64> = transaction.query_row(
        "SELECT MAX(sequence) FROM transcripts WHERE run_id=?1 AND NOT rewound",
        [run.to_string()],
        |row| row.get(0),
    )?;
    let sequence = sequence
        .map_or(Some(0), |sequence| sequence.checked_add(1))
        .ok_or(StoreError::Read(crate::ReadErrorKind::LimitExceeded))?;
    transaction.execute(
        "INSERT INTO transcripts(run_id,sequence,attempt,message_id,created_at,message_json)
         VALUES(?1,?2,?3,?4,?5,?6)",
        params![
            run.to_string(),
            sequence,
            attempt.get(),
            message.id().to_string(),
            crate::seat_view::timestamp_text(Timestamp::now()),
            serde_json::to_string(message)?,
        ],
    )?;
    Ok(())
}
fn validate_transcript_attempt(
    record: &RunRecord,
    attempt: AttemptId,
    is_compaction_summary: bool,
    is_cancellation_followup: bool,
) -> Result<(), StoreError> {
    if attempt > record.attempt {
        return Err(StoreError::Run(crate::RunErrorKind::InvalidTransition));
    }
    let allowed = match record.state {
        RunState::Running => attempt == record.attempt,
        RunState::Completed | RunState::Failed | RunState::Interrupted => {
            is_compaction_summary && attempt == record.attempt
        }
        RunState::Cancelled => {
            (is_compaction_summary || is_cancellation_followup) && attempt == record.attempt
        }
    };
    if allowed {
        Ok(())
    } else {
        Err(StoreError::Run(crate::RunErrorKind::InvalidTransition))
    }
}
