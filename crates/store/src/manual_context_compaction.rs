use super::{
    Actor, AggregateId, ArtifactRef, AttemptId, CommandId, DomainEvent, EventEnvelope, ProjectId,
    RunId, SeatId, Store, StoreError, Timestamp, TranscriptRecord, append_event,
    is_queue_less_execution_task, next_aggregate_version, parse_id, validate_project_seat,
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
    include_input: bool,
    transcripts: Vec<TranscriptRecord>,
}

/// A durable transcript position after which provider context remains available.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TranscriptClearBoundary {
    pub run: RunId,
    pub sequence: u64,
}

impl ChatHistorySource {
    #[must_use]
    pub fn input(&self) -> &ArtifactRef {
        &self.input
    }

    #[must_use]
    pub fn include_input(&self) -> bool {
        self.include_input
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
        now: Timestamp,
    ) -> Result<Option<TranscriptClearBoundary>, StoreError> {
        self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            validate_project_seat(&transaction, project, seat)?;
            super::seat_view::ensure_automatic_admission(&transaction, project, seat, now)?;
            let active: bool = transaction.query_row(
                "SELECT EXISTS(SELECT 1 FROM runs WHERE project_id=?1 AND owner_seat=?2 AND state IN ('running','uncertain'))
                 OR EXISTS(SELECT 1 FROM attempts a JOIN runs r ON r.id=a.run_id WHERE r.project_id=?1 AND a.owner_seat=?2 AND a.state='running')",
                params![project.to_string(), seat.to_string()],
                |row| row.get(0),
            )?;
            if active {
                return Err(StoreError::InvalidTransition);
            }

            let latest: Option<(String, i64)> = transaction
                .query_row(
                    "SELECT t.run_id,t.sequence
                       FROM transcripts t
                       JOIN runs r ON r.id=t.run_id
                      WHERE r.project_id=?1 AND r.owner_seat=?2
                      ORDER BY r.rowid DESC,t.sequence DESC LIMIT 1",
                    params![project.to_string(), seat.to_string()],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?;
            let Some((run, sequence)) = latest else {
                transaction.commit()?;
                return Ok(None);
            };
            let boundary = TranscriptClearBoundary {
                run: parse_id::<RunId>(&run)?,
                sequence: u64::try_from(sequence)
                    .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
            };
            let existing = load_transcript_clear_boundaries(&transaction, project, seat)?;
            if existing.last() == Some(&boundary) {
                transaction.commit()?;
                return Ok(Some(boundary));
            }

            let scope = Scope::new(project, None, None)
                .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?;
            append_event(
                &transaction,
                &scope,
                AggregateId::Seat(seat),
                next_aggregate_version(&transaction, "seat", &seat.to_string())?,
                command_id,
                Actor::User,
                DomainEvent::TranscriptContextCleared {
                    seat,
                    run: boundary.run,
                    sequence: boundary.sequence,
                },
            )?;
            transaction.commit()?;
            Ok(Some(boundary))
        })
    }

    /// Returns durable seat-run order and all distinct transcript clear positions in one snapshot.
    ///
    /// # Errors
    /// Returns an error for an invalid project/seat scope or malformed event data.
    pub fn transcript_clear_context(
        &self,
        project: ProjectId,
        seat: SeatId,
    ) -> Result<(Vec<RunId>, Vec<TranscriptClearBoundary>), StoreError> {
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
            validate_project_seat(&transaction, project, seat)?;
            let (runs, boundaries) = load_transcript_clear_context(&transaction, project, seat)?;
            transaction.commit()?;
            Ok((runs, boundaries))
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
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
            validate_project_seat(&transaction, project, seat)?;
            super::seat_view::ensure_automatic_admission(&transaction, project, seat, now)?;
            let active: bool = transaction.query_row(
                "SELECT EXISTS(SELECT 1 FROM runs WHERE project_id=?1 AND owner_seat=?2 AND state IN ('running','uncertain'))
                 OR EXISTS(SELECT 1 FROM attempts a JOIN runs r ON r.id=a.run_id WHERE r.project_id=?1 AND a.owner_seat=?2 AND a.state='running')",
                params![project.to_string(), seat.to_string()],
                |row| row.get(0),
            )?;
            if active {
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
            let mut transcript_records = load_transcripts(&transaction, source_run)?;
            let (runs, boundaries) = load_transcript_clear_context(&transaction, project, seat)?;
            if let Some(boundary) = boundaries.last() {
                let Some(boundary_run_index) = runs.iter().position(|run| *run == boundary.run)
                else {
                    return Err(StoreError::MalformedRecord);
                };
                transcript_records.retain(|record| {
                    runs.iter()
                        .position(|run| *run == record.run)
                        .is_some_and(|run_index| {
                            run_index > boundary_run_index
                                || (run_index == boundary_run_index
                                    && record.sequence > boundary.sequence)
                        })
                });
            }
            let chat_history_sources = load_completed_chat_history_sources(&transaction, project, seat)?;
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

fn load_transcript_clear_boundaries(
    transaction: &Transaction<'_>,
    project: ProjectId,
    seat: SeatId,
) -> Result<Vec<TranscriptClearBoundary>, StoreError> {
    let mut statement = transaction.prepare(
        "SELECT e.payload
           FROM events e
          WHERE e.project_id=?1
            AND json_extract(e.payload,'$.event.kind')='transcript_context_cleared'
            AND json_extract(e.payload,'$.event.data.seat')=?2
          ORDER BY e.cursor",
    )?;
    let rows = statement.query_map(params![project.to_string(), seat.to_string()], |row| {
        row.get::<_, String>(0)
    })?;
    let mut boundaries = Vec::new();
    for row in rows {
        let envelope: EventEnvelope = serde_json::from_str(&row?).map_err(StoreError::from)?;
        let DomainEvent::TranscriptContextCleared {
            seat: event_seat,
            run,
            sequence,
        } = envelope.event
        else {
            continue;
        };
        if event_seat != seat {
            continue;
        }
        let boundary = TranscriptClearBoundary { run, sequence };
        if !boundaries.contains(&boundary) {
            boundaries.push(boundary);
        }
    }
    Ok(boundaries)
}

fn load_transcript_clear_context(
    transaction: &Transaction<'_>,
    project: ProjectId,
    seat: SeatId,
) -> Result<(Vec<RunId>, Vec<TranscriptClearBoundary>), StoreError> {
    let mut statement = transaction
        .prepare("SELECT id FROM runs WHERE project_id=?1 AND owner_seat=?2 ORDER BY rowid")?;
    let runs = statement
        .query_map(params![project.to_string(), seat.to_string()], |row| {
            row.get::<_, String>(0)
        })?
        .map(|row| {
            let run = row?;
            parse_id::<RunId>(&run)
        })
        .collect::<Result<Vec<_>, StoreError>>()?;
    drop(statement);
    let boundaries = load_transcript_clear_boundaries(transaction, project, seat)?;
    Ok((runs, boundaries))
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
                include_input: true,
                transcripts,
            });
        }
    }
    let (runs, boundaries) = load_transcript_clear_context(transaction, project, seat)?;
    if let Some(boundary) = boundaries.last() {
        let Some(boundary_run_index) = runs.iter().position(|run| *run == boundary.run) else {
            return Err(StoreError::MalformedRecord);
        };
        for source in &mut sources {
            source.include_input = runs
                .iter()
                .position(|run| *run == source.input_run)
                .is_some_and(|run_index| run_index > boundary_run_index);
            source.transcripts.retain(|record| {
                runs.iter()
                    .position(|run| *run == record.run)
                    .is_some_and(|run_index| {
                        run_index > boundary_run_index
                            || (run_index == boundary_run_index
                                && record.sequence > boundary.sequence)
                    })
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
