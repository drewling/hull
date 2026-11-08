use super::validate_project_seat;
use crate::{RunRecord, SeatTranscriptRunSource, Store, StoreError, parse_id, parse_run_state};
use hull_core::{ProjectId, RunId, SeatId, TaskId};
use rusqlite::{OptionalExtension, TransactionBehavior, params};
use std::collections::BTreeSet;

fn decode_run_record(
    row: Option<(String, String)>,
    project: ProjectId,
    expected_run: Option<RunId>,
    expected_task: Option<TaskId>,
) -> Result<Option<RunRecord>, StoreError> {
    row.map(|(context_json, state)| {
        let context: hull_core::RunContext = serde_json::from_str(&context_json)?;
        if context.scope.project() != project
            || expected_run.is_some_and(|run| context.run != run)
            || expected_task.is_some_and(|task| context.task != task)
        {
            return Err(StoreError::MalformedRecord);
        }
        let state = parse_run_state(&state)?;
        Ok(RunRecord { context, state })
    })
    .transpose()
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
        project: ProjectId,
        seat: SeatId,
    ) -> Result<Vec<SeatTranscriptRunSource>, StoreError> {
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
            validate_project_seat(&transaction, project, seat)?;
            let mut statement = transaction.prepare(
                "SELECT r.id,r.task_id,wi.artifact_json
                   FROM runs r
                   LEFT JOIN work_execution_inputs wi
                     ON wi.task_id=r.task_id AND wi.project_id=r.project_id
                  WHERE r.project_id=?1 AND r.owner_seat=?2
                  ORDER BY r.rowid",
            )?;
            let rows =
                statement.query_map(params![project.to_string(), seat.to_string()], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, Option<String>>(2)?,
                    ))
                })?;
            let mut sources = Vec::new();
            for row in rows {
                let (run, task, input) = row?;
                sources.push(SeatTranscriptRunSource {
                    run: parse_id::<RunId>(&run)?,
                    task: parse_id::<TaskId>(&task)?,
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
        project: ProjectId,
        run: RunId,
    ) -> Result<Option<RunRecord>, StoreError> {
        self.with_connection(|connection| {
            let row: Option<(String, String)> = connection
                .query_row(
                    "SELECT context_json,state
                     FROM runs WHERE project_id=?1 AND id=?2",
                    params![project.to_string(), run.to_string()],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?;
            decode_run_record(row, project, Some(run), None)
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
            let row: Option<(String, String)> = connection
                .query_row(
                    "SELECT context_json,state
                     FROM runs
                     WHERE project_id=?1 AND task_id=?2 ORDER BY rowid DESC LIMIT 1",
                    params![project.to_string(), task.to_string()],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?;
            decode_run_record(row, project, None, Some(task))
        })
    }

    /// Reads the newest run for one project task after validating the caller's live Lead run.
    ///
    /// Lead authority and the task-run lookup share one SQLite read snapshot.
    ///
    /// # Errors
    /// Returns `TodoNotAuthorized` when the supplied run is not owned by the current project Lead,
    /// or a storage/projection error.
    pub fn latest_task_run_for_project_lead(
        &self,
        run: RunId,
        owner: SeatId,
        project: ProjectId,
        task: TaskId,
    ) -> Result<Option<RunRecord>, StoreError> {
        self.with_connection(|connection| {
            let transaction = connection.unchecked_transaction()?;
            crate::validate_run_owner(&transaction, run, project, owner)?;
            if !crate::project_lead::lead_matches(&transaction, project, owner)? {
                return Err(StoreError::TodoNotAuthorized);
            }
            let row: Option<(String, String)> = transaction
                .query_row(
                    "SELECT context_json,state
                     FROM runs
                     WHERE project_id=?1 AND task_id=?2 ORDER BY rowid DESC LIMIT 1",
                    params![project.to_string(), task.to_string()],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?;
            let record = decode_run_record(row, project, None, Some(task))?;
            transaction.commit()?;
            Ok(record)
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
            let mut statement = transaction.prepare(
                "SELECT task_id,context_json,state
                 FROM runs
                 WHERE project_id=?1 ORDER BY rowid DESC",
            )?;
            let mut rows = statement.query([project.to_string()])?;
            let mut remaining = tasks.iter().copied().collect::<BTreeSet<_>>();
            let mut records = Vec::with_capacity(tasks.len());
            while !remaining.is_empty() {
                let Some(row) = rows.next()? else {
                    break;
                };
                let task = parse_id::<TaskId>(&row.get::<_, String>(0)?)?;
                if remaining.remove(&task) {
                    let record = decode_run_record(
                        Some((row.get(1)?, row.get(2)?)),
                        project,
                        None,
                        Some(task),
                    )?
                    .ok_or(StoreError::MalformedRecord)?;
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
        project: ProjectId,
        seat: SeatId,
    ) -> Result<Option<RunId>, StoreError> {
        self.with_connection(|connection| {
            let run: Option<String> = connection
                .query_row(
                    "SELECT id FROM runs WHERE project_id=?1 AND owner_seat=?2 ORDER BY rowid DESC LIMIT 1",
                    params![project.to_string(), seat.to_string()],
                    |row| row.get(0),
                )
                .optional()?;
            run.map(|run| parse_id::<RunId>(&run)).transpose()
        })
    }
}
