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
use task_result_pages::{TaskResultIdentity, task_result_page};
pub(crate) use task_result_pages::{capture_final_reply, newest_reply};

/// The requester's own turns, plus outstanding dependencies of its answer.
pub enum TaskReplies {
    Finished(Vec<RunId>),
    Waiting {
        active: Vec<RunId>,
        pending: Vec<(ProjectId, SeatId)>,
    },
    Stopped,
    Question,
}

impl Store {
    /// Read shell reservations and results even while their seat is busy and delivery waits.
    pub fn shell_activity(
        &self,
        project: Option<ProjectId>,
        run: RunId,
    ) -> Result<Vec<(String, Option<String>)>, StoreError> {
        self.with_connection(|connection| {
            let mut statement = connection.prepare(
                "SELECT shell_task_id, continuation_context
                 FROM wake_intents WHERE source_run_id=?1 AND project_id IS ?2
                 AND shell_task_id IS NOT NULL AND (stop_reason IS NULL OR continuation_context IS NOT NULL)",
            )?;
            let rows = statement.query_map(
                params![run.to_string(), project.map(|id| id.to_string())],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )?;
            Ok(rows.collect::<Result<_, _>>()?)
        })
    }

    /// Read the request, its still-owed replies and the commands it left running in one snapshot.
    /// An answer in transit still counts until its requester has admitted it or finished the
    /// running turn that read it.
    pub fn task_replies(&self, project: ProjectId, run: RunId) -> Result<TaskReplies, StoreError> {
        self.with_connection(|connection| {
            let record = crate::runs::load_run(connection, run)?;
            let task = record
                .context
                .task()
                .filter(|_| record.context.project() == Some(project))
                .ok_or(StoreError::Run(crate::RunErrorKind::NotFound))?;
            // Most prompts leave nothing behind. Use the indexes before walking any history.
            let unfinished: bool = connection.query_row(
                "SELECT EXISTS(SELECT 1 FROM tasks WHERE requester_run=?1 AND needs_no_answer=0)
                     OR EXISTS(SELECT 1 FROM wake_intents WHERE source_run_id=?1
                         AND shell_task_id IS NOT NULL AND stop_reason IS NULL)",
                [run.to_string()],
                |row| row.get(0),
            )?;
            if !unfinished && record.state != RunState::Running {
                return Ok(TaskReplies::Finished(vec![run]));
            }
            let mut statement = connection.prepare(
                "WITH RECURSIVE requests(task) AS (
                    SELECT id FROM tasks WHERE id=?1 AND project_id=?2
                    UNION
                    SELECT sent.id FROM requests
                    JOIN runs sender ON sender.task_id=requests.task
                    JOIN tasks sent ON sent.requester_run=sender.id
                    WHERE sent.needs_no_answer=0 AND (sent.reply_message_id IS NULL
                        OR EXISTS(SELECT 1 FROM pending_messages WHERE id=sent.reply_message_id))
                )
                SELECT requests.task=?1, tasks.state, r.id, r.state,
                    EXISTS(SELECT 1 FROM decisions WHERE source_run_id=r.id AND state='open'),
                    tasks.project_id,tasks.owner,r.task_id IS ?1
                FROM requests JOIN tasks ON tasks.id=requests.task
                LEFT JOIN runs r ON r.task_id=requests.task
                    -- A result can come back in a turn on other work, which then answers this too.
                    OR (requests.task=?1 AND r.id IN (SELECT run_id FROM transcripts
                        JOIN tasks sent ON sent.reply_message_id=message_id
                        JOIN runs sender ON sender.id=sent.requester_run
                        WHERE sender.task_id=?1 AND sent.requester_seat=sender.seat_id AND NOT transcripts.rewound)) ORDER BY r.rowid",
            )?;
            let mut runs = Vec::new();
            let mut active = Vec::new();
            let mut pending = Vec::new();
            let mut waiting: bool = connection.query_row(
                "SELECT EXISTS(SELECT 1 FROM wake_intents WHERE task_id=?1
                     AND shell_task_id IS NOT NULL AND state='pending' AND stop_reason IS NULL)",
                [task.to_string()],
                |row| row.get(0),
            )?;
            let mut ended = false;
            let mut rows = statement.query(params![task.to_string(), project.to_string()])?;
            while let Some(row) = rows.next()? {
                let own: bool = row.get(0)?;
                let question: bool = row.get(4)?;
                if !own && row.get::<_, String>(1)? == "cancelled" {
                    return Ok(TaskReplies::Stopped);
                }
                waiting |= !own;
                let Some(id) = row.get::<_, Option<String>>(2)? else {
                    pending.push((
                        parse_id(&row.get::<_, String>(5)?)?,
                        parse_id(&row.get::<_, String>(6)?)?,
                    ));
                    continue;
                };
                let run = parse_id(&id)?;
                let state = parse_run_state(&row.get::<_, String>(3)?)?;
                if state == RunState::Running {
                    active.push(run);
                } else if question {
                    return Ok(TaskReplies::Question);
                } else if own {
                    runs.push(run);
                    // Another turn's failure leaves the result to be read again.
                    ended |= state != RunState::Completed && row.get::<_, bool>(7)?;
                }
            }
            Ok(if ended || (!waiting && active.is_empty()) {
                TaskReplies::Finished(runs)
            } else {
                TaskReplies::Waiting { active, pending }
            })
        })
    }

    /// Returns every run after the seat's last clear with its task's saved input, oldest first.
    /// Cleared runs stay stored.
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
                "SELECT r.id,r.task_id,wi.input_json,r.state,r.error,r.started_at,
                        (SELECT requester_name || ': ' || reason FROM chat_resets WHERE seat_id=?2 AND first_run=r.id),
                        wake.source_run_id
                   FROM runs r
                   LEFT JOIN tasks wi
                     ON wi.id=r.task_id AND wi.project_id=r.project_id
                  LEFT JOIN wake_intents wake
                     ON wake.delivered_run_id=r.id AND wake.shell_task_id IS NOT NULL
                  WHERE r.project_id IS ?1 AND r.seat_id=?2 AND NOT r.rewound
                    -- Positive markers are transcript cutoffs. Negative markers are run
                    -- boundaries, so a clear also excludes completed runs with no transcript.
                    AND NOT EXISTS(SELECT 1 FROM transcripts t
                                    WHERE t.run_id=r.id AND t.id<?3)
                    AND (?3 >= 0 OR r.rowid >= -?3)
                  ORDER BY r.rowid",
            )?;
            let rows = statement.query_map(
                params![
                    project.map(|project| project.to_string()),
                    seat.to_string(),
                    crate::chat_reset::shown_from(&transaction, seat)?
                ],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, Option<String>>(1)?,
                        row.get::<_, Option<String>>(2)?,
                        row.get::<_, String>(3)?,
                        row.get::<_, Option<String>>(4)?,
                        row.get::<_, String>(5)?,
                        row.get::<_, Option<String>>(6)?,
                        row.get::<_, Option<String>>(7)?,
                    ))
                },
            )?;
            let mut sources = Vec::new();
            for row in rows {
                let (run, task, input, state, error, started_at, fresh_start, shell_completion_source) = row?;
                if project.is_some() != task.is_some() {
                    return Err(StoreError::Persistence(
                        crate::PersistenceError::MalformedRecord,
                    ));
                }
                sources.push(SeatTranscriptRunSource {
                    run: parse_id::<RunId>(&run)?,
                    state: parse_run_state(&state)?,
                    error,
                    task: task.as_deref().map(parse_id::<TaskId>).transpose()?,
                    input: input
                        .map(|input| serde_json::from_str(&input).map_err(StoreError::from))
                        .transpose()?,
                    started_at: crate::parse_timestamp(&started_at)?,
                    fresh_start,
                    shell_completion_source: shell_completion_source
                        .as_deref()
                        .map(parse_id::<RunId>)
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
            let page = task_result_page(
                &transaction,
                self.inner.cursor_key_file.as_ref(),
                identity,
                record,
                request,
            )?;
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
            let page = task_result_page(
                &transaction,
                self.inner.cursor_key_file.as_ref(),
                identity,
                record,
                request,
            )?;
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
