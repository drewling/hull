use super::validate_seat_scope;
use crate::{
    RUN_COLUMNS, RunRecord, SeatTranscriptRunSource, Store, StoreError, parse_id, parse_run,
    raw_run, runs::parse_run_state,
};
use hull_core::{AttemptId, ProjectId, RunId, RunState, SeatId, TaskId};
use rusqlite::{OptionalExtension, Transaction, TransactionBehavior, params};
use std::collections::BTreeSet;

#[cfg(test)]
mod tests;

mod task_result_pages;
pub use task_result_pages::{TaskResultCursor, TaskResultPage, TaskResultPageRequest};
use task_result_pages::{
    TaskResultIdentity, TaskResultScanCursor, TaskResultScope, TaskResultTextSource,
    TaskTextStreamCursor, sign_page_cursor, task_high_water, task_result_scan_page,
    task_result_text_page, task_transcript_row, validate_task_result_scope,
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
                    return Err(StoreError::Persistence(
                        crate::PersistenceError::MalformedRecord,
                    ));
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
            let identity = TaskResultIdentity {
                caller_run,
                caller_attempt: None,
                caller_owner,
                project,
                task,
            };
            let Some(record) = self.latest_task_result_record(&transaction, identity, &request)?
            else {
                transaction.commit()?;
                return Ok(None);
            };
            let page =
                self.task_result_page_in_transaction(&transaction, identity, record, request)?;
            let page = sign_page_cursor(page, self.inner.cursor_key_file.as_ref())?;
            transaction.commit()?;
            Ok(Some(page))
        })
    }

    /// Reads a bounded task-result page for the live Hull host run.
    ///
    /// Caller identity, attempt, project visibility, task ownership and the selected worker run
    /// are checked in the same SQLite transaction as transcript paging.
    ///
    /// # Errors
    /// Returns an error for an invalid Hull caller, inactive project, task outside the project,
    /// stale cursor, transcript gaps or malformed data.
    pub fn latest_task_result_page_for_hull_owner(
        &self,
        caller_run: RunId,
        caller_attempt: AttemptId,
        project: ProjectId,
        task: TaskId,
        request: TaskResultPageRequest,
    ) -> Result<Option<TaskResultPage>, StoreError> {
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
            let identity = TaskResultIdentity {
                caller_run,
                caller_attempt: Some(caller_attempt),
                caller_owner: self.hull_seat_id(),
                project,
                task,
            };
            let Some(record) = self.latest_task_result_record(&transaction, identity, &request)?
            else {
                transaction.commit()?;
                return Ok(None);
            };
            let page =
                self.task_result_page_in_transaction(&transaction, identity, record, request)?;
            let page = sign_page_cursor(page, self.inner.cursor_key_file.as_ref())?;
            transaction.commit()?;
            Ok(Some(page))
        })
    }

    fn latest_task_result_record(
        &self,
        transaction: &Transaction<'_>,
        identity: TaskResultIdentity,
        request: &TaskResultPageRequest,
    ) -> Result<Option<RunRecord>, StoreError> {
        if let Some(attempt) = identity.caller_attempt {
            let caller = crate::runs::load_run(transaction, identity.caller_run)?;
            if caller.attempt != attempt
                || caller.context.project().is_some()
                || caller.context.task().is_some()
            {
                return Err(StoreError::Work(crate::WorkErrorKind::WrongOwner));
            }
            crate::runs::validate_live_run(transaction, &caller, self.hull_seat_id())?;
            validate_seat_scope(transaction, None, self.hull_seat_id()).map_err(
                |error| match error {
                    StoreError::Team(crate::TeamErrorKind::SeatNotFound) => {
                        StoreError::Work(crate::WorkErrorKind::WrongOwner)
                    }
                    other => other,
                },
            )?;
            let task_exists: bool = transaction.query_row(
                "SELECT EXISTS(SELECT 1 FROM tasks WHERE id=?1 AND project_id=?2)",
                params![identity.task.to_string(), identity.project.to_string()],
                |row| row.get(0),
            )?;
            if !task_exists {
                return Err(StoreError::Work(crate::WorkErrorKind::TaskNotFound));
            }
        } else {
            crate::validate_run_owner(
                transaction,
                identity.caller_run,
                identity.project,
                identity.caller_owner,
            )?;
            crate::validate_project_seat(transaction, identity.project, identity.caller_owner)?;
        }
        super::ensure_project_active(transaction, identity.project)?;
        let record = transaction
            .query_row(
                &format!(
                    "SELECT {RUN_COLUMNS} FROM runs
                     WHERE project_id=?1 AND task_id=?2 ORDER BY rowid DESC LIMIT 1"
                ),
                params![identity.project.to_string(), identity.task.to_string()],
                raw_run,
            )
            .optional()?
            .map(parse_run)
            .transpose()?;
        let Some(record) = record else {
            return if matches!(request, TaskResultPageRequest::Start) {
                Ok(None)
            } else {
                Err(StoreError::Read(crate::ReadErrorKind::InvalidCursor))
            };
        };
        super::validate_project_seat(transaction, identity.project, record.context.owner)?;
        if record.context.task() != Some(identity.task) {
            return Err(StoreError::Persistence(
                crate::PersistenceError::MalformedRecord,
            ));
        }
        Ok(Some(record))
    }

    fn task_result_page_in_transaction(
        &self,
        transaction: &Transaction<'_>,
        identity: TaskResultIdentity,
        record: RunRecord,
        request: TaskResultPageRequest,
    ) -> Result<TaskResultPage, StoreError> {
        match request {
            TaskResultPageRequest::Start => {
                Self::start_task_result_page(transaction, identity, record)
            }
            TaskResultPageRequest::Continue(cursor) => {
                self.continue_task_result_page(transaction, &identity, &record, &cursor)
            }
        }
    }

    fn start_task_result_page(
        transaction: &Transaction<'_>,
        identity: TaskResultIdentity,
        record: RunRecord,
    ) -> Result<TaskResultPage, StoreError> {
        if record.state != RunState::Completed {
            return Ok(TaskResultPage::NoResult { run: record });
        }
        let Some(high_water_sequence) = task_high_water(transaction, record.context.run)? else {
            return Ok(TaskResultPage::NoResult { run: record });
        };
        let scope = TaskResultScope {
            caller_run: identity.caller_run,
            caller_attempt: identity.caller_attempt,
            caller_owner: identity.caller_owner,
            project: identity.project,
            task: identity.task,
            target_run: record.context.run,
            high_water_sequence,
        };
        let mut cursor = TaskResultScanCursor {
            scope,
            next_sequence: Some(high_water_sequence),
            candidate: None,
        };
        task_result_scan_page(transaction, &record, &mut cursor)
    }

    fn continue_task_result_page(
        &self,
        transaction: &Transaction<'_>,
        identity: &TaskResultIdentity,
        record: &RunRecord,
        cursor: &TaskResultCursor,
    ) -> Result<TaskResultPage, StoreError> {
        let high_water = task_high_water(transaction, record.context.run)?
            .ok_or(StoreError::Read(crate::ReadErrorKind::InvalidCursor))?;
        let key_file = self.inner.cursor_key_file.as_ref().ok_or(StoreError::Read(
            crate::ReadErrorKind::CursorSigningUnavailable,
        ))?;
        cursor.verify(key_file)?;
        let scope = cursor.scope();
        validate_task_result_scope(*identity, record, scope, high_water)?;
        match cursor {
            TaskResultCursor::Scan { next_sequence, .. } => {
                if next_sequence.is_none_or(|next| next > scope.high_water_sequence) {
                    return Err(StoreError::Read(crate::ReadErrorKind::InvalidCursor));
                }
                let mut scan_cursor = cursor.scan_cursor()?;
                task_result_scan_page(transaction, record, &mut scan_cursor)
            }
            TaskResultCursor::Text { .. } => {
                Self::continue_task_result_text_page(transaction, record, scope, cursor)
            }
        }
    }

    fn continue_task_result_text_page(
        transaction: &Transaction<'_>,
        record: &RunRecord,
        scope: TaskResultScope,
        cursor: &TaskResultCursor,
    ) -> Result<TaskResultPage, StoreError> {
        let TaskResultCursor::Text {
            sequence,
            message,
            row_id,
            serialized_length,
            text_length,
            text_offset,
            raw_offset,
            string_end,
            after_block_offset,
            in_text_string,
            ..
        } = cursor
        else {
            return Err(StoreError::Read(crate::ReadErrorKind::InvalidCursor));
        };
        if *sequence > scope.high_water_sequence
            || *row_id <= 0
            || *serialized_length == 0
            || *text_length == 0
            || *text_offset == 0
            || *text_offset >= *text_length
        {
            return Err(StoreError::Read(crate::ReadErrorKind::InvalidCursor));
        }
        let row = task_transcript_row(transaction, record.context.run, *sequence)?
            .ok_or(StoreError::Read(crate::ReadErrorKind::InvalidCursor))?;
        if row.row_id != *row_id
            || row.message != *message
            || row.serialized_length != *serialized_length
        {
            return Err(StoreError::Read(crate::ReadErrorKind::InvalidCursor));
        }
        let stream = TaskTextStreamCursor {
            raw_offset: *raw_offset,
            string_end: *string_end,
            after_block_offset: *after_block_offset,
            in_text_string: *in_text_string,
        };
        if !stream.is_valid(*serialized_length) {
            return Err(StoreError::Read(crate::ReadErrorKind::InvalidCursor));
        }
        task_result_text_page(
            transaction,
            record,
            &TaskResultTextSource {
                scope,
                row,
                text_length: *text_length,
            },
            *text_offset,
            stream,
        )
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
            return Err(StoreError::Read(crate::ReadErrorKind::LimitExceeded));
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
