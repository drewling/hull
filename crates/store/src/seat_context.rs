use super::{
    ArtifactRef, ProjectId, RUN_COLUMNS, RunId, RunRecord, SeatId, Store, StoreError,
    TranscriptRecord, parse_id, parse_run, raw_run, validate_project_seat,
};
use hull_core::TaskId;
use rusqlite::{OptionalExtension, Transaction, TransactionBehavior, params};
use std::collections::HashSet;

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

    /// Returns the seat's completed conversation history that is still in context.
    ///
    /// # Errors
    /// Returns a Store error for an invalid project/seat scope or malformed persisted data.
    pub fn completed_chat_history(
        &self,
        project: ProjectId,
        seat: SeatId,
    ) -> Result<Vec<ChatHistory>, StoreError> {
        let rows = self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
            validate_project_seat(&transaction, project, seat)?;
            let rows = capture_chat_history(&transaction, project, seat)?;
            transaction.commit()?;
            Ok(rows)
        })?;
        decode_chat_history(rows)
    }

    /// Returns the Hull lead's completed runs' transcripts that are still in context, oldest
    /// first. The Hull lead has no tasks, so each run is its own entry.
    ///
    /// # Errors
    /// Returns a Store error for malformed persisted data.
    pub fn host_chat_history(&self) -> Result<Vec<ChatHistory>, StoreError> {
        let rows = self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
            let seat: String = transaction.query_row(
                "SELECT id FROM seats WHERE project_id IS NULL AND role='lead'",
                [], |row| row.get(0),
            )?;
            let seat = parse_id::<SeatId>(&seat)?;
            let start = context_start(&transaction, seat)?;
            let runs = {
                let mut statement = transaction.prepare(
                    "SELECT id FROM runs WHERE project_id IS NULL AND seat_id=?1 AND state='completed' ORDER BY rowid",
                )?;
                let rows = statement.query_map([seat.to_string()], |row| row.get::<_, String>(0))?;
                rows.collect::<Result<Vec<_>, _>>()?
            };
            let rows = runs.into_iter().map(|run| {
                let transcripts = crate::transcript::capture_transcripts(&transaction, &run, start)?;
                Ok((run, transcripts))
            }).collect::<Result<Vec<_>, StoreError>>()?;
            transaction.commit()?;
            Ok(rows)
        })?;
        rows.into_iter()
            .map(|(run, transcripts)| {
                Ok((
                    None,
                    crate::transcript::decode_transcripts(parse_id(&run)?, transcripts)?,
                ))
            })
            .collect()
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
    ) -> Result<RunRecord, StoreError> {
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
            validate_project_seat(&transaction, project, seat)?;
            if seat_has_active_run(&transaction, project, seat)? {
                return Err(StoreError::InvalidTransition);
            }
            transaction
                .query_row(
                    &format!(
                        "SELECT {RUN_COLUMNS} FROM runs
                          WHERE project_id=?1 AND seat_id=?2 AND state='completed'
                          ORDER BY rowid DESC LIMIT 1"
                    ),
                    params![project.to_string(), seat.to_string()],
                    raw_run,
                )
                .optional()?
                .ok_or(StoreError::RunNotFound)
                .and_then(parse_run)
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
            "SELECT EXISTS(SELECT 1 FROM runs WHERE project_id=?1 AND seat_id=?2 AND state='running')",
            params![project.to_string(), seat.to_string()],
            |row| row.get(0),
        )
        .map_err(StoreError::from)
}

type RawChatHistory = (
    String,
    String,
    Option<String>,
    bool,
    Vec<crate::transcript::RawTranscript>,
);

fn capture_chat_history(
    transaction: &Transaction<'_>,
    project: ProjectId,
    seat: SeatId,
) -> Result<Vec<RawChatHistory>, StoreError> {
    let start = context_start(transaction, seat)?;
    let mut statement = transaction.prepare(
        "SELECT r.id,t.id,t.execution_input_json,
                EXISTS(SELECT 1 FROM transcripts x WHERE x.run_id=r.id AND x.id<?3)
           FROM runs r
           JOIN tasks t ON t.id=r.task_id
          WHERE t.project_id=r.project_id
            AND r.project_id=?1 AND r.seat_id=?2 AND r.state='completed'
          ORDER BY r.rowid",
    )?;
    let rows = statement.query_map(
        params![project.to_string(), seat.to_string(), start],
        |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, Option<String>>(2)?,
                row.get::<_, bool>(3)?,
            ))
        },
    )?;
    rows.map(|row| {
        let (run, task, artifact, before_start) = row?;
        let transcripts = crate::transcript::capture_transcripts(transaction, &run, start)?;
        Ok((run, task, artifact, before_start, transcripts))
    })
    .collect()
}

fn decode_chat_history(rows: Vec<RawChatHistory>) -> Result<Vec<ChatHistory>, StoreError> {
    let mut history = Vec::new();
    let mut seen_tasks = HashSet::<TaskId>::new();
    for (run_id, task_id, artifact_json, before_start, raw_transcripts) in rows {
        let task = parse_id::<TaskId>(&task_id)?;
        let transcripts =
            crate::transcript::decode_transcripts(parse_id(&run_id)?, raw_transcripts)?;
        let input = if seen_tasks.insert(task) && !before_start {
            artifact_json
                .as_deref()
                .map(serde_json::from_str)
                .transpose()?
        } else {
            None
        };
        history.push((input, transcripts));
    }
    Ok(history)
}
