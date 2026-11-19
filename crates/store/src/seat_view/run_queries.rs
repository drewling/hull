use super::validate_seat_scope;
use crate::{
    RUN_COLUMNS, RunRecord, SeatTranscriptRunSource, Store, StoreError, parse_id, parse_run,
    raw_run, runs::parse_run_state,
};
use hull_core::{MessageId, ProjectId, Role, RunId, RunState, SeatId, TaskId};
use rusqlite::{OptionalExtension, TransactionBehavior, params};
use std::collections::BTreeSet;

#[cfg(test)]
mod tests;

type TaskRunResult = (RunRecord, Result<Option<(MessageId, String)>, StoreError>);

mod task_result_pages;
use task_result_pages::{
    TASK_RESULT_MAX_BYTES, TaskResultIdentity, TaskResultScanCursor, TaskResultScope,
    TaskResultTextSource, sign_page_cursor, task_high_water, task_message_metadata,
    task_result_scan_page, task_result_text_page, task_transcript_row, validate_task_result_scope,
};
pub use task_result_pages::{
    TaskResultCursor, TaskResultPage, TaskResultPageRequest, TaskResultScanCandidate,
};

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

    /// Reads a bounded page of the latest completed task run's final assistant text.
    ///
    /// Every request rechecks caller authority, project state, target ownership and latest-run
    /// identity. Transcript JSON stays inside SQLite; only validated assistant Text pages cross
    /// the Store boundary.
    ///
    /// # Errors
    /// Returns an error for invalid authority, stale cursors, transcript gaps or malformed data.
    pub fn latest_task_result_page_for_owner(
        &self,
        caller_run: RunId,
        caller_owner: SeatId,
        project: ProjectId,
        task: TaskId,
        request: TaskResultPageRequest,
    ) -> Result<Option<TaskResultPage>, StoreError> {
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
            crate::validate_run_owner(&transaction, caller_run, project, caller_owner)?;
            super::ensure_project_active(&transaction, project)?;
            crate::validate_project_seat(&transaction, project, caller_owner)?;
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
            let Some(record) = record else {
                if matches!(request, TaskResultPageRequest::Start) {
                    transaction.commit()?;
                    return Ok(None);
                }
                return Err(StoreError::InvalidTranscriptCursor);
            };
            super::validate_project_seat(&transaction, project, record.context.owner)?;
            if record.context.task() != Some(task) {
                return Err(StoreError::MalformedRecord);
            }
            let identity = TaskResultIdentity {
                caller_run,
                caller_owner,
                project,
                task,
            };
            let page = match request {
                TaskResultPageRequest::Start => {
                    if record.state != RunState::Completed {
                        TaskResultPage::NoResult { run: record }
                    } else if let Some(high_water_sequence) =
                        task_high_water(&transaction, record.context.run)?
                    {
                        let scope = TaskResultScope {
                            caller_run,
                            caller_owner,
                            project,
                            task,
                            target_run: record.context.run,
                            high_water_sequence,
                        };
                        task_result_scan_page(
                            &transaction,
                            &record,
                            TaskResultScanCursor {
                                scope,
                                next_sequence: Some(high_water_sequence),
                                candidate: None,
                            },
                        )?
                    } else {
                        TaskResultPage::NoResult { run: record }
                    }
                }
                TaskResultPageRequest::Continue(cursor) => {
                    let high_water = task_high_water(&transaction, record.context.run)?
                        .ok_or(StoreError::InvalidTranscriptCursor)?;
                    let key_file = self
                        .inner
                        .cursor_key_file
                        .as_ref()
                        .ok_or(StoreError::CursorSigningUnavailable)?;
                    cursor.verify(key_file)?;
                    let scope = cursor.scope();
                    validate_task_result_scope(identity, &record, scope, high_water)?;
                    match &cursor {
                        TaskResultCursor::Scan {
                            next_sequence,
                            candidate,
                            ..
                        } => {
                            if next_sequence.is_none_or(|next| next > scope.high_water_sequence)
                                || candidate.as_ref().is_some_and(|candidate| {
                                    *next_sequence != Some(candidate.sequence)
                                        || candidate.sequence > scope.high_water_sequence
                                        || candidate.text_scan_offset >= candidate.text_length
                                })
                            {
                                return Err(StoreError::InvalidTranscriptCursor);
                            }
                            task_result_scan_page(&transaction, &record, cursor.scan_cursor()?)?
                        }
                        TaskResultCursor::Text {
                            sequence,
                            message,
                            row_id,
                            serialized_length,
                            text_length,
                            text_offset,
                            ..
                        } => {
                            if *sequence > scope.high_water_sequence
                                || *row_id <= 0
                                || *serialized_length == 0
                                || *text_length == 0
                                || *text_offset == 0
                                || *text_offset >= *text_length
                            {
                                return Err(StoreError::InvalidTranscriptCursor);
                            }
                            let row =
                                task_transcript_row(&transaction, record.context.run, *sequence)?
                                    .ok_or(StoreError::InvalidTranscriptCursor)?;
                            if row.row_id != *row_id
                                || row.message != *message
                                || row.serialized_length != *serialized_length
                            {
                                return Err(StoreError::InvalidTranscriptCursor);
                            }
                            let metadata = task_message_metadata(&transaction, &row)?;
                            if metadata.role != Role::Assistant
                                || metadata.text_length != *text_length
                            {
                                return Err(StoreError::InvalidTranscriptCursor);
                            }
                            task_result_text_page(
                                &transaction,
                                &record,
                                TaskResultTextSource {
                                    scope,
                                    row,
                                    text_length: metadata.text_length,
                                },
                                *text_offset,
                            )?
                        }
                    }
                }
            };
            let page = sign_page_cursor(page, self.inner.cursor_key_file.as_ref())?;
            transaction.commit()?;
            Ok(Some(page))
        })
    }

    /// Compatibility read for callers that still require the complete result within 1 MiB.
    /// Runtime uses `latest_task_result_page_for_owner` for larger results.
    pub fn latest_task_result_for_owner(
        &self,
        run: RunId,
        owner: SeatId,
        project: ProjectId,
        task: TaskId,
    ) -> Result<Option<TaskRunResult>, StoreError> {
        let mut request = TaskResultPageRequest::Start;
        let mut record = None;
        let mut message = None;
        let mut text = String::new();
        loop {
            let page =
                match self.latest_task_result_page_for_owner(run, owner, project, task, request) {
                    Ok(page) => page,
                    Err(error) => {
                        return match record {
                            Some(record) => Ok(Some((record, Err(error)))),
                            None => Err(error),
                        };
                    }
                };
            let Some(page) = page else {
                return Ok(None);
            };
            match page {
                TaskResultPage::Scanning { run, .. } => {
                    return Ok(Some((run, Err(StoreError::LimitExceeded))));
                }
                TaskResultPage::NoResult { run } => return Ok(Some((run, Ok(None)))),
                TaskResultPage::Text {
                    run,
                    message: current_message,
                    text: page_text,
                    next_cursor,
                } => {
                    if message.is_some_and(|previous| previous != current_message) {
                        return Ok(Some((run, Err(StoreError::InvalidTranscriptCursor))));
                    }
                    if next_cursor.as_ref().is_some_and(|cursor| match cursor {
                        TaskResultCursor::Text { text_length, .. } => {
                            *text_length > TASK_RESULT_MAX_BYTES as u64
                        }
                        TaskResultCursor::Scan { .. } => false,
                    }) || text
                        .len()
                        .checked_add(page_text.len())
                        .is_none_or(|length| length > TASK_RESULT_MAX_BYTES)
                    {
                        return Ok(Some((run, Err(StoreError::LimitExceeded))));
                    }
                    message = Some(current_message);
                    text.push_str(&page_text);
                    if let Some(cursor) = next_cursor {
                        record = Some(run);
                        request = TaskResultPageRequest::Continue(cursor);
                    } else {
                        return Ok(Some((run, Ok(Some((current_message, text))))));
                    }
                }
            }
        }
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
