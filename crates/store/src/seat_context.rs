use super::{
    ArtifactRef, AttemptId, ProjectId, RunId, SeatId, Store, StoreError, TranscriptRecord,
    is_queue_less_execution_task, parse_id, validate_project_seat,
};
use hull_core::{AttemptRouteSnapshot, TaskId};
use rusqlite::{OptionalExtension, Transaction, TransactionBehavior, params};
use std::collections::HashMap;

#[cfg(test)]
mod tests;

/// One chat task's authored input (absent once the context start moved past it) and the
/// transcript messages that are still in context.
pub type ChatHistory = (Option<ArtifactRef>, Vec<TranscriptRecord>);

impl Store {
    /// Moves the seat's context start past every message written so far, so history loads only
    /// what comes next.
    ///
    /// # Errors
    /// Returns `InvalidTransition` when the seat has an active run.
    pub fn clear_transcript_context(
        &self,
        project: ProjectId,
        seat: SeatId,
    ) -> Result<(), StoreError> {
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            validate_project_seat(&transaction, project, seat)?;
            if seat_has_active_run(&transaction, project, seat)? {
                return Err(StoreError::InvalidTransition);
            }
            transaction.execute(
                "UPDATE seats SET context_start_id=(SELECT COALESCE(MAX(id),0)+1 FROM transcripts)
                  WHERE id=?1",
                [seat.to_string()],
            )?;
            transaction.commit()?;
            Ok(())
        })
    }

    /// Returns the seat's completed queue-less chat history that is still in context. With a
    /// `current_task`, history is returned only when that task is also queue-less.
    ///
    /// # Errors
    /// Returns a Store error for an invalid project/seat scope or malformed persisted data.
    pub fn completed_chat_history(
        &self,
        project: ProjectId,
        seat: SeatId,
        current_task: Option<TaskId>,
    ) -> Result<Vec<ChatHistory>, StoreError> {
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
            validate_project_seat(&transaction, project, seat)?;
            if let Some(task) = current_task {
                let task_project: Option<String> = transaction
                    .query_row(
                        "SELECT project_id FROM tasks WHERE id=?1",
                        [task.to_string()],
                        |row| row.get(0),
                    )
                    .optional()?;
                if task_project.as_deref() != Some(&project.to_string())
                    || !is_queue_less_execution_task(&transaction, task)?
                {
                    return Ok(Vec::new());
                }
            }
            let history = load_chat_history(&transaction, project, seat)?;
            transaction.commit()?;
            Ok(history)
        })
    }

    /// Returns the seat's latest completed run, attempt and route: the place a compaction
    /// summary is appended. The active-run check runs in the same read snapshot.
    ///
    /// # Errors
    /// Returns `InvalidTransition` when the seat has an active run and `RunNotFound` when it has
    /// no completed run.
    pub fn manual_compaction_target(
        &self,
        project: ProjectId,
        seat: SeatId,
    ) -> Result<(RunId, AttemptId, AttemptRouteSnapshot), StoreError> {
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
            validate_project_seat(&transaction, project, seat)?;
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
            let (run, attempt, route) = latest.ok_or(StoreError::RunNotFound)?;
            Ok((
                parse_id(&run)?,
                parse_id(&attempt)?,
                serde_json::from_str(&route)?,
            ))
        })
    }

    /// Returns a run's transcript messages that are still in the seat's context.
    ///
    /// # Errors
    /// Returns a database or serialization error if persisted rows cannot be read.
    pub fn context_transcripts(
        &self,
        seat: SeatId,
        run: RunId,
    ) -> Result<Vec<TranscriptRecord>, StoreError> {
        self.with_connection(|connection| {
            let start = context_start(connection, seat)?;
            crate::transcript::load_transcripts(connection, run, start)
        })
    }
}

fn context_start(connection: &rusqlite::Connection, seat: SeatId) -> Result<i64, StoreError> {
    Ok(connection.query_row(
        "SELECT context_start_id FROM seats WHERE id=?1",
        [seat.to_string()],
        |row| row.get(0),
    )?)
}

fn seat_has_active_run(
    transaction: &Transaction<'_>,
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

fn load_chat_history(
    transaction: &Transaction<'_>,
    project: ProjectId,
    seat: SeatId,
) -> Result<Vec<ChatHistory>, StoreError> {
    let start = context_start(transaction, seat)?;
    let mut statement = transaction.prepare(
        "SELECT r.id,t.id,wi.artifact_json,
                EXISTS(SELECT 1 FROM transcripts x WHERE x.run_id=r.id AND x.id<?3)
           FROM runs r
           JOIN tasks t ON t.id=r.task_id
           JOIN work_execution_inputs wi ON wi.task_id=t.id AND wi.project_id=r.project_id
          WHERE r.project_id=?1 AND r.owner_seat=?2 AND r.state='completed'
          ORDER BY r.rowid",
    )?;
    let rows = statement.query_map(
        params![project.to_string(), seat.to_string(), start],
        |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, bool>(3)?,
            ))
        },
    )?;
    let mut history: Vec<ChatHistory> = Vec::new();
    let mut task_entries = HashMap::<TaskId, usize>::new();
    for row in rows {
        let (run_id, task_id, artifact_json, before_start) = row?;
        let task = parse_id::<TaskId>(&task_id)?;
        if !is_queue_less_execution_task(transaction, task)? {
            continue;
        }
        let transcripts =
            crate::transcript::load_transcripts(transaction, parse_id(&run_id)?, start)?;
        if let Some(index) = task_entries.get(&task).copied() {
            history
                .get_mut(index)
                .ok_or(StoreError::MalformedRecord)?
                .1
                .extend(transcripts);
        } else {
            task_entries.insert(task, history.len());
            let input = if before_start {
                None
            } else {
                Some(serde_json::from_str(&artifact_json)?)
            };
            history.push((input, transcripts));
        }
    }
    Ok(history)
}
