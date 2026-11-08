use super::{
    Actor, AggregateId, ArtifactRef, AttemptId, CommandId, DomainEvent, ProjectId, RunId, SeatId,
    Store, StoreError, Timestamp, TranscriptRecord, append_event, is_queue_less_execution_task,
    next_aggregate_version, parse_id, validate_project_seat,
};
use hull_core::{AttemptRouteSnapshot, Scope, TaskId};
use rusqlite::{OptionalExtension, Transaction, TransactionBehavior, params};

#[cfg(test)]
mod tests;

/// One completed queue-less chat task's authored input and transcript messages.
#[derive(Clone, Debug, PartialEq)]
pub struct ChatHistorySource {
    input: ArtifactRef,
    input_run: RunId,
    transcripts: Vec<TranscriptRecord>,
}

impl ChatHistorySource {
    #[must_use]
    pub fn input(&self) -> &ArtifactRef {
        &self.input
    }

    #[must_use]
    pub fn input_run(&self) -> RunId {
        self.input_run
    }

    #[must_use]
    pub fn transcripts(&self) -> &[TranscriptRecord] {
        &self.transcripts
    }
}

/// Completed conversation data used to produce a plain compaction summary message.
#[derive(Clone, Debug, PartialEq)]
pub struct ManualCompactionSource {
    source_run: RunId,
    source_attempt: AttemptId,
    source_attempt_route: AttemptRouteSnapshot,
    transcript_records: Vec<TranscriptRecord>,
    chat_history_sources: Vec<ChatHistorySource>,
}

impl ManualCompactionSource {
    #[must_use]
    pub fn source_run(&self) -> RunId {
        self.source_run
    }

    #[must_use]
    pub fn source_attempt(&self) -> AttemptId {
        self.source_attempt
    }

    #[must_use]
    pub fn source_attempt_route(&self) -> &AttemptRouteSnapshot {
        &self.source_attempt_route
    }

    #[must_use]
    pub fn transcript_records(&self) -> &[TranscriptRecord] {
        &self.transcript_records
    }

    #[must_use]
    pub fn chat_history_sources(&self) -> &[ChatHistorySource] {
        &self.chat_history_sources
    }
}

impl Store {
    /// Persists a clear boundary at the latest transcript message for an idle seat.
    ///
    /// # Errors
    /// Returns an error when the seat is active or controlled, or persisted state is malformed.
    pub fn clear_transcript_context(
        &self,
        project: ProjectId,
        seat: SeatId,
        command_id: CommandId,
    ) -> Result<(), StoreError> {
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            validate_project_seat(&transaction, project, seat)?;
            if seat_has_active_run(&transaction, project, seat)? {
                return Err(StoreError::InvalidTransition);
            }
            let latest: Option<(String, i64)> = transaction
                .query_row(
                    "SELECT r.id,COALESCE(MAX(t.sequence),0)
                       FROM runs r
                       LEFT JOIN transcripts t ON t.run_id=r.id
                      WHERE r.project_id=?1 AND r.owner_seat=?2
                      GROUP BY r.id
                      ORDER BY r.rowid DESC LIMIT 1",
                    params![project.to_string(), seat.to_string()],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?;
            if let Some((run, sequence)) = latest {
                append_event(
                    &transaction,
                    &Scope::new(project, None, None).map_err(|source| {
                        StoreError::caused(StoreError::MalformedRecord, source)
                    })?,
                    AggregateId::Seat(seat),
                    next_aggregate_version(&transaction, "seat", &seat.to_string())?,
                    command_id,
                    Actor::User,
                    DomainEvent::TranscriptContextCleared {
                        seat,
                        run: parse_id::<RunId>(&run)?,
                        sequence: u64::try_from(sequence).map_err(|source| {
                            StoreError::caused(StoreError::MalformedRecord, source)
                        })?,
                    },
                )?;
            }
            transaction.commit()?;
            Ok(())
        })
    }

    /// Returns completed queue-less chat history sources when the current task is also queue-less.
    ///
    /// # Errors
    /// Returns a Store error for an invalid project/seat scope or malformed persisted data.
    pub fn completed_chat_history_sources(
        &self,
        project: ProjectId,
        seat: SeatId,
        current_task: TaskId,
    ) -> Result<Vec<ChatHistorySource>, StoreError> {
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
            validate_project_seat(&transaction, project, seat)?;
            let current_project: Option<String> = transaction
                .query_row(
                    "SELECT project_id FROM tasks WHERE id=?1",
                    [current_task.to_string()],
                    |row| row.get(0),
                )
                .optional()?;
            if current_project.as_deref() != Some(&project.to_string())
                || !is_queue_less_execution_task(&transaction, current_task)?
            {
                return Ok(Vec::new());
            }
            let result = load_completed_chat_history_sources(&transaction, project, seat)?;
            transaction.commit()?;
            Ok(result)
        })
    }

    /// Captures the latest completed source and related chat history for plain summarization.
    /// Human control and idle-seat admission are checked in the same read snapshot.
    ///
    /// # Errors
    /// Returns an error when the seat is controlled, has an active run, has no completed source,
    /// or persisted records cannot be read.
    pub fn manual_compaction_source(
        &self,
        project: ProjectId,
        seat: SeatId,
        now: Timestamp,
    ) -> Result<ManualCompactionSource, StoreError> {
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
            validate_project_seat(&transaction, project, seat)?;
            super::seat_view::ensure_automatic_admission(&transaction, project, seat, now)?;
            if seat_has_active_run(&transaction, project, seat)? {
                return Err(StoreError::InvalidTransition);
            }
            let latest: Option<(String, String, String)> = transaction
                .query_row(
                    "SELECT r.id,a.attempt_id,a.route_json
                       FROM runs r
                       JOIN attempts a ON a.run_id=r.id
                      WHERE r.project_id=?1 AND r.owner_seat=?2 AND a.owner_seat=?2
                        AND r.state='completed' AND a.state='completed'
                      ORDER BY r.rowid DESC,a.rowid DESC LIMIT 1",
                    params![project.to_string(), seat.to_string()],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                )
                .optional()?;
            let Some((run_id, attempt_id, route_json)) = latest else {
                return Err(StoreError::RunNotFound);
            };
            let source_run = parse_id::<RunId>(&run_id)?;
            let source_attempt = parse_id::<AttemptId>(&attempt_id)?;
            let source_attempt_route = serde_json::from_str(&route_json)?;
            let transcript_records = load_transcripts(&transaction, source_run)?;
            let chat_history_sources =
                load_completed_chat_history_sources(&transaction, project, seat)?;
            transaction.commit()?;
            Ok(ManualCompactionSource {
                source_run,
                source_attempt,
                source_attempt_route,
                transcript_records,
                chat_history_sources,
            })
        })
    }
}

fn seat_has_active_run(
    transaction: &rusqlite::Transaction<'_>,
    project: ProjectId,
    seat: SeatId,
) -> Result<bool, StoreError> {
    transaction
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM runs WHERE project_id=?1 AND owner_seat=?2 AND state IN ('running','uncertain'))
             OR EXISTS(SELECT 1 FROM attempts a JOIN runs r ON r.id=a.run_id WHERE r.project_id=?1 AND a.owner_seat=?2 AND a.state='running')",
            params![project.to_string(), seat.to_string()],
            |row| row.get(0),
        )
        .map_err(StoreError::from)
}

fn load_completed_chat_history_sources(
    transaction: &Transaction<'_>,
    project: ProjectId,
    seat: SeatId,
) -> Result<Vec<ChatHistorySource>, StoreError> {
    let mut statement = transaction.prepare(
        "SELECT r.id,t.id,wi.artifact_json
           FROM runs r
           JOIN tasks t ON t.id=r.task_id
           JOIN work_execution_inputs wi ON wi.task_id=t.id AND wi.project_id=r.project_id
          WHERE r.project_id=?1 AND r.owner_seat=?2 AND r.state='completed'
          ORDER BY r.rowid",
    )?;
    let rows = statement.query_map(params![project.to_string(), seat.to_string()], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
        ))
    })?;
    let mut sources: Vec<ChatHistorySource> = Vec::new();
    let mut task_sources = std::collections::HashMap::<TaskId, usize>::new();
    for row in rows {
        let (run_id, task_id, artifact_json) = row?;
        let task = parse_id::<TaskId>(&task_id)?;
        if !is_queue_less_execution_task(transaction, task)? {
            continue;
        }
        let run = parse_id::<RunId>(&run_id)?;
        let transcripts = load_transcripts(transaction, run)?;
        if let Some(source_index) = task_sources.get(&task).copied() {
            sources
                .get_mut(source_index)
                .ok_or(StoreError::MalformedRecord)?
                .transcripts
                .extend(transcripts);
        } else {
            let source_index = sources.len();
            task_sources.insert(task, source_index);
            sources.push(ChatHistorySource {
                input: serde_json::from_str(&artifact_json).map_err(StoreError::from)?,
                input_run: run,
                transcripts,
            });
        }
    }
    Ok(sources)
}

fn load_transcripts(
    connection: &rusqlite::Connection,
    run: RunId,
) -> Result<Vec<TranscriptRecord>, StoreError> {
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
                sequence: u64::try_from(sequence)
                    .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
                message: serde_json::from_str(&message)?,
                committed_at: None,
            })
        })
        .collect()
}
