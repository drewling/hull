use super::{
    ArtifactRef, ProjectId, RUN_COLUMNS, RunId, RunRecord, SeatId, Store, StoreError,
    TranscriptRecord, parse_id, parse_run, raw_run, validate_project_seat,
};
use hull_core::{Message, MessageId, TaskId};
use rusqlite::{OptionalExtension, Transaction, TransactionBehavior, params};
use std::collections::HashSet;

#[cfg(test)]
mod tests;

const MAX_CHAT_HISTORY_PROJECTION_MESSAGES: i64 = 1_024;

/// One chat task's authored input (absent once the context start moved past it) and the
/// transcript messages that are still in context.
pub type ChatHistory = (Option<ArtifactRef>, Vec<TranscriptRecord>);

impl Store {
    /// Moves the seat's context start past every run written so far, so history loads only what
    /// comes next. Positive markers remain legacy transcript cutoffs. Negative markers encode the
    /// first visible run row ID, which also clears completed runs without transcript rows.
    /// `None` selects the project-free Hull lead.
    ///
    /// # Errors
    /// Returns `InvalidTransition` when the seat has an active run.
    pub fn clear_transcript_context(
        &self,
        project: Option<ProjectId>,
        seat: SeatId,
    ) -> Result<(), StoreError> {
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            crate::seat_view::validate_seat_scope(&transaction, project, seat)?;
            if seat_has_active_run(&transaction, project, seat)? {
                return Err(StoreError::Run(crate::RunErrorKind::InvalidTransition));
            }
            transaction.execute(
                "UPDATE seats SET context_start_id=-(SELECT COALESCE(MAX(rowid),0)+1 FROM runs)
                  WHERE id=?1",
                [seat.to_string()],
            )?;
            transaction.commit()?;
            Ok(())
        })
    }

    /// Returns the seat's completed conversation history that is still in context.
    /// Display-only commit timestamps are omitted; transcript pages provide them for the UI.
    ///
    /// # Errors
    /// Returns a Store error for an invalid project/seat scope or malformed message/task-input data.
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

    /// Returns a conservative projection candidate from the latest completed run.
    ///
    /// The candidate is present only when a coverage marker in the latest 1,024 transcript rows
    /// targets an earlier transcript in that same run and context. The returned history starts at
    /// that target and contains at most 1,024 rows. Runtime must verify the target survives prompt
    /// filtering before using the projection and otherwise load [`Store::completed_chat_history`]
    /// exhaustively. This search bound never limits the exhaustive history API. No transcript is changed.
    ///
    /// # Errors
    /// Returns a Store error for an invalid project/seat scope or malformed candidate messages.
    pub fn completed_chat_history_projection(
        &self,
        project: ProjectId,
        seat: SeatId,
    ) -> Result<Option<(MessageId, MessageId, Vec<ChatHistory>)>, StoreError> {
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
            validate_project_seat(&transaction, project, seat)?;
            let projection = capture_chat_history_projection(&transaction, project, seat)?;
            transaction.commit()?;
            Ok(projection)
        })
    }

    /// Returns the Hull lead's completed runs' transcripts that are still in context, oldest
    /// first. The Hull lead has no tasks, so each run is its own entry.
    ///
    /// # Errors
    /// Returns a Store error for malformed persisted data.
    pub fn host_chat_history(&self) -> Result<Vec<ChatHistory>, StoreError> {
        let rows = self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
            let seat: String = transaction.query_row(
                "SELECT id FROM seats WHERE project_id IS NULL AND role='lead'",
                [],
                |row| row.get(0),
            )?;
            let seat = parse_id::<SeatId>(&seat)?;
            let start = context_start(&transaction, seat)?;
            let runs = {
                let mut statement = transaction.prepare(
                    "SELECT id FROM runs
                      WHERE project_id IS NULL AND seat_id=?1 AND state='completed'
                        AND (?2 >= 0 OR rowid >= -?2)
                      ORDER BY rowid",
                )?;
                let rows = statement.query_map(params![seat.to_string(), start], |row| {
                    row.get::<_, String>(0)
                })?;
                rows.collect::<Result<Vec<_>, _>>()?
            };
            let rows = runs
                .into_iter()
                .map(|run| {
                    let transcripts =
                        crate::transcript::capture_transcripts(&transaction, &run, start.max(0))?;
                    Ok((run, transcripts))
                })
                .collect::<Result<Vec<_>, StoreError>>()?;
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
            if seat_has_active_run(&transaction, Some(project), seat)? {
                return Err(StoreError::Run(crate::RunErrorKind::InvalidTransition));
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
                .ok_or(StoreError::Run(crate::RunErrorKind::NotFound))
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
            if start < 0 {
                let first_visible_run = start.checked_neg().ok_or(StoreError::Persistence(
                    crate::PersistenceError::MalformedRecord,
                ))?;
                let visible: bool = connection.query_row(
                    "SELECT rowid >= ?1 FROM runs WHERE id=?2",
                    params![first_visible_run, run.to_string()],
                    |row| row.get(0),
                )?;
                if !visible {
                    return Ok(Vec::new());
                }
            }
            crate::transcript::load_transcripts(connection, run, start.max(0))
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
    project: Option<ProjectId>,
    seat: SeatId,
) -> Result<bool, StoreError> {
    transaction
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM runs WHERE project_id IS ?1 AND seat_id=?2 AND state='running')",
            params![project.map(|project| project.to_string()), seat.to_string()],
            |row| row.get(0),
        )
        .map_err(StoreError::from)
}

type RawChatHistory = (String, String, Option<String>, bool, Vec<(i64, String)>);

fn capture_chat_history(
    transaction: &Transaction<'_>,
    project: ProjectId,
    seat: SeatId,
) -> Result<Vec<RawChatHistory>, StoreError> {
    let start = context_start(transaction, seat)?;
    let transcript_start = start.max(0);
    let mut statement = transaction.prepare(
        "SELECT r.id,t.id,t.execution_input_json,
                EXISTS(SELECT 1 FROM transcripts prior WHERE prior.run_id=r.id AND prior.id<?3)
           FROM runs r
           JOIN tasks t ON t.id=r.task_id
          WHERE t.project_id=r.project_id
            AND r.project_id=?1 AND r.seat_id=?2 AND r.state='completed'
            AND (?3 >= 0 OR r.rowid >= -?3)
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
        let mut transcript_statement = transaction.prepare(
            "SELECT sequence,message_json FROM transcripts
              WHERE run_id=?1 AND id>=?2 ORDER BY sequence",
        )?;
        let transcripts = transcript_statement
            .query_map(params![run, transcript_start], |row| {
                Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok((run, task, artifact, before_start, transcripts))
    })
    .collect()
}

fn capture_chat_history_projection(
    transaction: &Transaction<'_>,
    project: ProjectId,
    seat: SeatId,
) -> Result<Option<(MessageId, MessageId, Vec<ChatHistory>)>, StoreError> {
    let start = context_start(transaction, seat)?;
    let transcript_start = start.max(0);
    let run: Option<String> = transaction
        .query_row(
            "SELECT r.id FROM runs r
              JOIN tasks t ON t.id=r.task_id
              WHERE t.project_id=r.project_id
                AND r.project_id=?1 AND r.seat_id=?2 AND r.state='completed'
                AND (?3 >= 0 OR r.rowid >= -?3)
              ORDER BY r.rowid DESC LIMIT 1",
            params![project.to_string(), seat.to_string(), start],
            |row| row.get(0),
        )
        .optional()?;
    let Some(run) = run else {
        return Ok(None);
    };
    let last_sequence: Option<i64> = transaction
        .query_row(
            "SELECT sequence FROM transcripts
              WHERE run_id=?1 AND id>=?2 ORDER BY sequence DESC LIMIT 1",
            params![run, transcript_start],
            |row| row.get(0),
        )
        .optional()?;
    let Some(last_sequence) = last_sequence else {
        return Ok(None);
    };
    let Some((target_sequence, summary_id, covered_up_to)) =
        find_chat_history_projection_target(transaction, &run, transcript_start, last_sequence)?
    else {
        return Ok(None);
    };
    let raw = capture_chat_history_suffix(transaction, &run, transcript_start, target_sequence)?;
    let records = decode_chat_history_transcripts(parse_id(&run)?, raw)?;
    Ok(Some((summary_id, covered_up_to, vec![(None, records)])))
}

fn find_chat_history_projection_target(
    transaction: &Transaction<'_>,
    run: &str,
    start: i64,
    last_sequence: i64,
) -> Result<Option<(i64, MessageId, MessageId)>, StoreError> {
    let first_candidate_sequence =
        last_sequence.saturating_sub(MAX_CHAT_HISTORY_PROJECTION_MESSAGES - 1);
    let mut statement = transaction.prepare(
        "SELECT sequence,message_json FROM transcripts
          WHERE run_id=?1 AND id>=?2 AND sequence>=?3
            AND instr(message_json, '\"covered_up_to\":')>0
          ORDER BY sequence DESC",
    )?;
    let candidates = statement.query_map(params![run, start, first_candidate_sequence], |row| {
        Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
    })?;
    for candidate in candidates {
        let (summary_sequence, serialized_summary) = candidate?;
        let summary: Message = serde_json::from_str(&serialized_summary)?;
        let Some(covered_up_to) = summary.covered_up_to() else {
            continue;
        };
        let target_sequence: Option<i64> = transaction
            .query_row(
                "SELECT sequence FROM transcripts
                  WHERE run_id=?1 AND message_id=?2 AND id>=?3 AND sequence<?4",
                params![run, covered_up_to.to_string(), start, summary_sequence],
                |row| row.get(0),
            )
            .optional()?;
        let Some(target_sequence) = target_sequence else {
            return Ok(None);
        };
        if last_sequence
            .saturating_sub(target_sequence)
            .saturating_add(1)
            > MAX_CHAT_HISTORY_PROJECTION_MESSAGES
        {
            return Ok(None);
        }
        return Ok(Some((target_sequence, summary.id(), covered_up_to)));
    }
    Ok(None)
}

fn capture_chat_history_suffix(
    transaction: &Transaction<'_>,
    run: &str,
    start: i64,
    first_sequence: i64,
) -> Result<Vec<(i64, String)>, StoreError> {
    let mut statement = transaction.prepare(
        "SELECT sequence,message_json FROM transcripts
          WHERE run_id=?1 AND id>=?2 AND sequence>=?3 ORDER BY sequence",
    )?;
    let rows = statement.query_map(params![run, start, first_sequence], |row| {
        Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
    })?;
    rows.collect::<Result<Vec<_>, _>>()
        .map_err(StoreError::from)
}

fn decode_chat_history(rows: Vec<RawChatHistory>) -> Result<Vec<ChatHistory>, StoreError> {
    let mut history = Vec::new();
    let mut seen_tasks = HashSet::<TaskId>::new();
    for (run_id, task_id, artifact_json, before_start, raw_transcripts) in rows {
        let task = parse_id::<TaskId>(&task_id)?;
        let run = parse_id(&run_id)?;
        let transcripts = decode_chat_history_transcripts(run, raw_transcripts)?;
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

fn decode_chat_history_transcripts(
    run: RunId,
    raw: Vec<(i64, String)>,
) -> Result<Vec<TranscriptRecord>, StoreError> {
    raw.into_iter()
        .map(|(sequence, message)| {
            Ok(TranscriptRecord {
                run,
                sequence: u64::try_from(sequence).map_err(|source| {
                    StoreError::caused(
                        StoreError::Persistence(crate::PersistenceError::MalformedRecord),
                        source,
                    )
                })?,
                message: serde_json::from_str(&message)?,
                committed_at: None,
            })
        })
        .collect()
}
