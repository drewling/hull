use super::validate_seat_scope;
use crate::{
    RUN_COLUMNS, RunRecord, SeatTranscriptRunSource, Store, StoreError, parse_id, parse_run,
    raw_run, runs::parse_run_state,
};
use hull_core::{
    ContentBlock, Message, MessageId, ProjectId, Role, RunId, RunState, SeatId, TaskId,
};
use rusqlite::{OptionalExtension, Transaction, TransactionBehavior, params};
use std::collections::BTreeSet;

#[cfg(test)]
mod tests;

const TASK_RESULT_MAX_RECORDS: usize = 100;
const TASK_RESULT_MAX_BYTES: usize = 1_048_576;
type TaskRunResult = (RunRecord, Result<Option<(MessageId, String)>, StoreError>);
type RawTaskTranscript = (i64, Option<String>, i64, Option<String>, Option<String>);
const PREVIOUS_TASK_TRANSCRIPT: &str =
    "SELECT sequence, CASE WHEN octet_length(message_id)<=64 THEN message_id END,
                octet_length(message_json),
                CASE WHEN octet_length(message_json)<=?3 THEN message_json END,
                CASE WHEN octet_length(created_at)<=64 THEN created_at END
         FROM transcripts WHERE run_id=?1 AND (?2 IS NULL OR sequence<?2)
         ORDER BY sequence DESC LIMIT 1";

fn final_assistant_text(
    transaction: &Transaction<'_>,
    run: RunId,
) -> Result<Option<(MessageId, String)>, StoreError> {
    let mut statement = transaction.prepare(PREVIOUS_TASK_TRANSCRIPT)?;
    let mut before: Option<i64> = None;
    let mut remaining = TASK_RESULT_MAX_BYTES;
    for _ in 0..TASK_RESULT_MAX_RECORDS {
        let row: Option<RawTaskTranscript> = statement
            .query_row(
                params![
                    run.to_string(),
                    before,
                    i64::try_from(remaining).map_err(|_| StoreError::LimitExceeded)?
                ],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .optional()?;
        let Some((sequence, id, length, json, committed_at)) = row else {
            return if before.is_none_or(|sequence| sequence <= 1) {
                Ok(None)
            } else {
                Err(StoreError::TranscriptGap)
            };
        };
        if sequence < 0 || before.is_some_and(|prior| prior.checked_sub(1) != Some(sequence)) {
            return Err(StoreError::TranscriptGap);
        }
        let id: MessageId = parse_id(id.as_deref().ok_or(StoreError::MalformedRecord)?)?;
        crate::parse_timestamp(committed_at.as_deref().ok_or(StoreError::MalformedRecord)?)?;
        let length = usize::try_from(length).map_err(|_| StoreError::MalformedRecord)?;
        remaining = remaining
            .checked_sub(length)
            .ok_or(StoreError::LimitExceeded)?;
        let message: Message =
            serde_json::from_str(json.as_deref().ok_or(StoreError::LimitExceeded)?)?;
        if message.id() != id {
            return Err(StoreError::MalformedRecord);
        }
        if message.role() == Role::Assistant {
            let text = message
                .content()
                .iter()
                .filter_map(|block| match block {
                    ContentBlock::Text { text } => Some(text.as_str()),
                    _ => None,
                })
                .collect::<Vec<_>>()
                .join("");
            if !text.trim().is_empty() {
                return Ok(Some((id, text)));
            }
        }
        if sequence == 0 {
            return Ok(None);
        }
        before = Some(sequence);
    }
    Err(StoreError::LimitExceeded)
}

impl Store {
    /// Returns every run for a seat with its pinned task-input artifact, oldest first.
    ///
    /// The run list and input references come from one SQLite snapshot. Runtime verifies and
    /// decodes the artifact bytes outside the Store boundary.
    ///
    /// # Errors
    /// Returns an error if the project/seat is absent or stored run/input data is malformed.
    pub fn seat_transcript_run_sources(
        &self,
        project: Option<ProjectId>,
        seat: SeatId,
    ) -> Result<Vec<SeatTranscriptRunSource>, StoreError> {
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
            validate_seat_scope(&transaction, project, seat)?;
            let mut statement = transaction.prepare(
                "SELECT r.id,r.task_id,wi.execution_input_json,r.state
                   FROM runs r
                   LEFT JOIN tasks wi
                     ON wi.id=r.task_id AND wi.project_id=r.project_id
                  WHERE r.project_id IS ?1 AND r.seat_id=?2
                  ORDER BY r.rowid",
            )?;
            let rows = statement.query_map(
                params![project.map(|project| project.to_string()), seat.to_string()],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, Option<String>>(1)?,
                        row.get::<_, Option<String>>(2)?,
                        row.get::<_, String>(3)?,
                    ))
                },
            )?;
            let mut sources = Vec::new();
            for row in rows {
                let (run, task, input, state) = row?;
                if project.is_some() != task.is_some() {
                    return Err(StoreError::MalformedRecord);
                }
                sources.push(SeatTranscriptRunSource {
                    run: parse_id::<RunId>(&run)?,
                    state: parse_run_state(&state)?,
                    task: task.as_deref().map(parse_id::<TaskId>).transpose()?,
                    input: input
                        .map(|input| serde_json::from_str(&input).map_err(StoreError::from))
                        .transpose()?,
                });
            }
            drop(statement);
            transaction.commit()?;
            Ok(sources)
        })
    }

    /// Reads one exact run without materializing the project's run history.
    ///
    /// # Errors
    /// Returns an error if the query fails or the stored context or state is malformed.
    pub fn run_record(
        &self,
        project: Option<ProjectId>,
        run: RunId,
    ) -> Result<Option<RunRecord>, StoreError> {
        self.with_connection(|connection| {
            let transaction = connection.unchecked_transaction()?;
            let record = transaction
                .query_row(
                    &format!("SELECT {RUN_COLUMNS} FROM runs WHERE project_id IS ?1 AND id=?2"),
                    params![project.map(|project| project.to_string()), run.to_string()],
                    raw_run,
                )
                .optional()?
                .map(parse_run)
                .transpose()?;
            if let Some(record) = &record {
                validate_seat_scope(&transaction, project, record.context.owner)?;
            }
            transaction.commit()?;
            Ok(record)
        })
    }

    /// Reads the newest run for one task, ordered by durable insertion order.
    ///
    /// # Errors
    /// Returns an error if the query fails or the stored context or state is malformed.
    pub fn latest_run_for_task(
        &self,
        project: ProjectId,
        task: TaskId,
    ) -> Result<Option<RunRecord>, StoreError> {
        self.with_connection(|connection| {
            connection
                .query_row(
                    &format!(
                        "SELECT {RUN_COLUMNS} FROM runs
                         WHERE project_id=?1 AND task_id=?2 ORDER BY rowid DESC LIMIT 1"
                    ),
                    params![project.to_string(), task.to_string()],
                    raw_run,
                )
                .optional()?
                .map(parse_run)
                .transpose()
        })
    }

    /// Reads the latest task run and its final assistant text for a live project run owner.
    ///
    /// Authorization, run selection and bounded transcript selection share one SQLite snapshot.
    /// Oversized or malformed newer records and exhausted scan limits fail closed.
    ///
    /// # Errors
    /// Returns an error for invalid authority, exceeded bounds, or malformed stored data.
    pub fn latest_task_result_for_owner(
        &self,
        run: RunId,
        owner: SeatId,
        project: ProjectId,
        task: TaskId,
    ) -> Result<Option<TaskRunResult>, StoreError> {
        self.with_connection(|connection| {
            let transaction = connection.unchecked_transaction()?;
            crate::validate_run_owner(&transaction, run, project, owner)?;
            super::ensure_project_active(&transaction, project)?;
            crate::validate_project_seat(&transaction, project, owner)?;
            let record = transaction
                .query_row(
                    &format!(
                        "SELECT {RUN_COLUMNS} FROM runs
                         WHERE project_id=?1 AND task_id=?2 ORDER BY rowid DESC LIMIT 1"
                    ),
                    params![project.to_string(), task.to_string()],
                    raw_run,
                )
                .optional()?
                .map(parse_run)
                .transpose()?;
            let result = match record {
                Some(record) => {
                    super::validate_project_seat(&transaction, project, record.context.owner)?;
                    let text = if record.state == RunState::Completed {
                        final_assistant_text(&transaction, record.context.run)
                    } else {
                        Ok(None)
                    };
                    Some((record, text))
                }
                None => None,
            };
            transaction.commit()?;
            Ok(result)
        })
    }

    /// Reads the newest run for each requested task without scanning run history into memory.
    ///
    /// The task set is complete-or-error and bounded to ten thousand identifiers. Each result is
    /// selected by durable insertion order within the same SQLite read transaction.
    ///
    /// # Errors
    /// Returns an error for an oversized task set, a failed query, or malformed stored records.
    pub fn latest_runs_for_tasks(
        &self,
        project: ProjectId,
        tasks: &[TaskId],
    ) -> Result<Vec<RunRecord>, StoreError> {
        if tasks.len() > 10_000 {
            return Err(StoreError::LimitExceeded);
        }
        self.with_connection(|connection| {
            let transaction = connection.unchecked_transaction()?;
            let mut statement = transaction.prepare(&format!(
                "SELECT {RUN_COLUMNS} FROM runs WHERE project_id=?1 ORDER BY rowid DESC"
            ))?;
            let mut rows = statement.query([project.to_string()])?;
            let mut remaining = tasks.iter().copied().collect::<BTreeSet<_>>();
            let mut records = Vec::with_capacity(tasks.len());
            while !remaining.is_empty() {
                let Some(row) = rows.next()? else {
                    break;
                };
                let record = parse_run(raw_run(row)?)?;
                if record
                    .context
                    .task()
                    .is_some_and(|task| remaining.remove(&task))
                {
                    records.push(record);
                }
            }
            drop(rows);
            drop(statement);
            transaction.commit()?;
            Ok(records)
        })
    }

    /// Returns the most recently inserted run for a seat in a project.
    ///
    /// This follows the durable run insertion order used by startup snapshots, rather than
    /// treating the run identifier as a recency key.
    ///
    /// # Errors
    ///
    /// Returns a Store error if the query fails or the persisted run ID is malformed.
    pub fn latest_run_for_seat(
        &self,
        project: Option<ProjectId>,
        seat: SeatId,
    ) -> Result<Option<RunId>, StoreError> {
        self.with_connection(|connection| {
            let transaction = connection.unchecked_transaction()?;
            validate_seat_scope(&transaction, project, seat)?;
            let run: Option<String> = transaction
                .query_row(
                    "SELECT id FROM runs WHERE project_id IS ?1 AND seat_id=?2 ORDER BY rowid DESC LIMIT 1",
                    params![project.map(|project| project.to_string()), seat.to_string()],
                    |row| row.get(0),
                )
                .optional()?;
            let run = run.map(|run| parse_id::<RunId>(&run)).transpose()?;
            transaction.commit()?;
            Ok(run)
        })
    }
}
