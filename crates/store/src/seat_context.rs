use super::{
    ProjectId, RUN_COLUMNS, RunId, RunRecord, SeatId, Store, StoreError, TranscriptRecord,
    parse_id, parse_run, raw_run,
};
use hull_core::{Message, MessageId, Role};
use rusqlite::{OptionalExtension, Transaction, TransactionBehavior, params};

#[cfg(test)]
mod tests;

/// One chat task's saved input messages (absent once the context start moved past it) and the
/// transcript messages that are still in context.
pub type ChatHistory = (Option<Vec<Message>>, Vec<TranscriptRecord>, bool);

impl Store {
    /// Moves the seat's context start past every run written so far, so history loads only what
    /// comes next. Positive markers remain transcript cutoffs. Negative markers encode the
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
            crate::chat_reset::drop_waiting_reset(&transaction, seat)?;
            transaction.execute(
                "UPDATE seats SET context_start_id=-(SELECT COALESCE(MAX(rowid),0)+1 FROM runs)
                  WHERE id=?1",
                [seat.to_string()],
            )?;
            crate::usage::forget_context_readings(&transaction, seat)?;
            transaction.commit()?;
            Ok(())
        })
    }

    /// Ends the seat's chat at `message`: an agent reply is kept and everything after it is left
    /// out, a user message is left out with everything after it and returned so the caller can
    /// put it back for editing. Rows stay stored for usage and work records, and files or other
    /// actions already taken are untouched. `None` selects the project-free Hull lead.
    ///
    /// # Errors
    /// Returns `InvalidTransition` when the seat has an active run and `RunNotFound` when
    /// `message` is not a user message or agent reply in the seat's chat.
    pub fn rewind_chat(
        &self,
        project: Option<ProjectId>,
        seat: SeatId,
        message: MessageId,
    ) -> Result<Option<Message>, StoreError> {
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            crate::seat_view::validate_seat_scope(&transaction, project, seat)?;
            if seat_has_active_run(&transaction, project, seat)? {
                return Err(StoreError::Run(crate::RunErrorKind::InvalidTransition));
            }
            let found = find_rewind_target(&transaction, project, seat, message)?
                .filter(|found| matches!(found.message.role(), Role::User | Role::Assistant))
                .ok_or(StoreError::Run(crate::RunErrorKind::NotFound))?;
            let is_user = found.message.role() == Role::User;
            // Going back past a fresh start gives the seat that earlier chat again.
            let start = context_start(&transaction, seat)?;
            if start < 0 && found.run_rowid < -start {
                transaction.execute(
                    "UPDATE seats SET context_start_id=?2 WHERE id=?1",
                    params![
                        seat.to_string(),
                        crate::chat_reset::start_before(&transaction, seat, found.run_rowid)?
                    ],
                )?;
            }
            transaction.execute(
                "UPDATE transcripts SET rewound=1 WHERE run_id=?1 AND sequence>?2",
                params![found.run, found.sequence - i64::from(is_user)],
            )?;
            transaction.execute(
                "UPDATE runs SET rewound=1
                  WHERE project_id IS ?1 AND seat_id=?2
                    AND (rowid>?3 OR (id=?4 AND NOT EXISTS(
                          SELECT 1 FROM transcripts WHERE run_id=?4 AND NOT rewound)))",
                params![
                    project.map(|project| project.to_string()),
                    seat.to_string(),
                    found.run_rowid,
                    found.run,
                ],
            )?;
            crate::usage::forget_context_readings(&transaction, seat)?;
            if is_user {
                // A task's saved input replays on its next run, so the rewound message and the
                // input after it go too.
                let input: Option<(String, String)> = transaction
                    .query_row(
                        "SELECT t.id,t.input_json FROM runs r JOIN tasks t ON t.id=r.task_id
                          WHERE r.id=?1 AND t.input_json IS NOT NULL",
                        [&found.run],
                        |row| Ok((row.get(0)?, row.get(1)?)),
                    )
                    .optional()?;
                if let Some((task, input)) = input {
                    let mut input: Vec<Message> = serde_json::from_str(&input)?;
                    if let Some(index) = input.iter().position(|saved| saved.id() == message) {
                        input.truncate(index);
                        transaction.execute(
                            "UPDATE tasks SET input_json=?2 WHERE id=?1",
                            params![task, serde_json::to_string(&input)?],
                        )?;
                    }
                }
            }
            transaction.commit()?;
            Ok(is_user.then_some(found.message))
        })
    }

    /// Returns the seat's completed conversation history that is still in context.
    /// Display-only commit timestamps are omitted; transcript pages provide them for the UI.
    /// Rows are decoded one at a time, so no raw copy of the chat is held beside the result.
    ///
    /// # Errors
    /// Returns a Store error for an invalid project/seat scope or malformed message/task-input data.
    pub fn completed_chat_history(
        &self,
        project: ProjectId,
        seat: SeatId,
    ) -> Result<Vec<ChatHistory>, StoreError> {
        self.chat_history(Some(project), seat, None)
    }

    /// Returns the Hull lead's completed runs' transcripts that are still in context, oldest
    /// first. The Hull lead has no tasks, so each run is its own entry.
    ///
    /// # Errors
    /// Returns a Store error for malformed persisted data.
    pub fn host_chat_history(&self) -> Result<Vec<ChatHistory>, StoreError> {
        self.chat_history(None, SeatId::HULL_LEAD, None)
    }

    /// Returns the history from the newest valid compaction summary's coverage target onward,
    /// across run boundaries, for the Hull lead (`None`) or a project seat.
    ///
    /// A summary is valid when the message it covers up to appears earlier in the same context.
    /// `None` means no summary qualifies and the caller loads the full history. Runtime must
    /// verify the target survives prompt filtering before using the slice and otherwise load the
    /// full history. No transcript is changed.
    ///
    /// # Errors
    /// Returns a Store error for an invalid project/seat scope or malformed persisted messages.
    pub fn chat_history_from_summary(
        &self,
        project: Option<ProjectId>,
        seat: SeatId,
    ) -> Result<Option<(MessageId, MessageId, Vec<ChatHistory>)>, StoreError> {
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
            crate::seat_view::validate_seat_scope(&transaction, project, seat)?;
            let start = context_start(&transaction, seat)?;
            let Some(found) = find_summary_target(&transaction, project, seat, start)? else {
                return Ok(None);
            };
            let history =
                read_chat_history(&transaction, project, seat, start, Some(&found.resume))?;
            transaction.commit()?;
            Ok(Some((found.summary, found.covered_up_to, history)))
        })
    }

    /// When the seat's latest finished turn still in its chat ended.
    ///
    /// # Errors
    /// Returns a database error or a malformed saved timestamp.
    pub fn last_turn_ended_at(
        &self,
        project: Option<ProjectId>,
        seat: SeatId,
    ) -> Result<Option<hull_core::Timestamp>, StoreError> {
        self.with_connection(|connection| {
            connection
                .query_row(
                    "SELECT ended_at FROM runs WHERE project_id IS ?1 AND seat_id=?2
                        AND ended_at IS NOT NULL AND NOT rewound ORDER BY rowid DESC LIMIT 1",
                    params![project.map(|project| project.to_string()), seat.to_string()],
                    |row| row.get::<_, String>(0),
                )
                .optional()?
                .map(|at| crate::parse_timestamp(&at))
                .transpose()
        })
    }

    fn chat_history(
        &self,
        project: Option<ProjectId>,
        seat: SeatId,
        resume: Option<&Resume>,
    ) -> Result<Vec<ChatHistory>, StoreError> {
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
            crate::seat_view::validate_seat_scope(&transaction, project, seat)?;
            let start = context_start(&transaction, seat)?;
            let history = read_chat_history(&transaction, project, seat, start, resume)?;
            transaction.commit()?;
            Ok(history)
        })
    }

    /// Returns the seat's latest finished run and attempt: the place a compaction
    /// summary is appended. The active-run check runs in the same read snapshot.
    ///
    /// # Errors
    /// Returns `InvalidTransition` when the seat has an active run and `RunNotFound` when it has
    /// no finished run.
    pub fn manual_compaction_target(
        &self,
        project: Option<ProjectId>,
        seat: SeatId,
    ) -> Result<RunRecord, StoreError> {
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
            crate::seat_view::validate_seat_scope(&transaction, project, seat)?;
            if seat_has_active_run(&transaction, project, seat)? {
                return Err(StoreError::Run(crate::RunErrorKind::InvalidTransition));
            }
            transaction
                .query_row(
                    &format!(
                        "SELECT {RUN_COLUMNS} FROM runs
                          WHERE project_id IS ?1 AND seat_id=?2 AND state IN ('completed','failed','cancelled','interrupted') AND NOT rewound
                          ORDER BY rowid DESC LIMIT 1"
                    ),
                    params![project.map(|project| project.to_string()), seat.to_string()],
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

/// The message a rewind ends the chat at, and the run holding it. A user message that only
/// exists in a task's saved input sits before every row of the task's first run.
struct RewindTarget {
    run: String,
    run_rowid: i64,
    sequence: i64,
    message: Message,
}

fn find_rewind_target(
    transaction: &Transaction<'_>,
    project: Option<ProjectId>,
    seat: SeatId,
    message: MessageId,
) -> Result<Option<RewindTarget>, StoreError> {
    let project = project.map(|project| project.to_string());
    let start = crate::chat_reset::shown_from(transaction, seat)?;
    let (seat, message_text) = (seat.to_string(), message.to_string());
    let in_transcript = transaction
        .query_row(
            "SELECT r.id,r.rowid,t.sequence,t.message_json FROM transcripts t
               JOIN runs r ON r.id=t.run_id
              WHERE r.project_id IS ?1 AND r.seat_id=?2 AND NOT r.rewound AND NOT t.rewound
                AND (?3 >= 0 OR r.rowid >= -?3) AND t.id>=?4 AND t.message_id=?5",
            params![project, seat, start, start.max(0), message_text],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, i64>(2)?,
                    row.get::<_, String>(3)?,
                ))
            },
        )
        .optional()?;
    if let Some((run, run_rowid, sequence, json)) = in_transcript {
        return Ok(Some(RewindTarget {
            run,
            run_rowid,
            sequence,
            message: serde_json::from_str(&json)?,
        }));
    }
    let in_input = transaction
        .query_row(
            "SELECT r.id,r.rowid,t.input_json FROM runs r JOIN tasks t ON t.id=r.task_id
              WHERE r.project_id IS ?1 AND r.seat_id=?2 AND NOT r.rewound
                AND (?3 >= 0 OR r.rowid >= -?3) AND instr(t.input_json,?4)>0
                AND NOT EXISTS(SELECT 1 FROM runs earlier
                                WHERE earlier.task_id=r.task_id AND earlier.seat_id=r.seat_id
                                  AND earlier.rowid<r.rowid AND NOT earlier.rewound
                                  AND (?3 >= 0 OR earlier.rowid >= -?3))",
            params![project, seat, start, message_text],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, String>(2)?,
                ))
            },
        )
        .optional()?;
    let Some((run, run_rowid, input)) = in_input else {
        return Ok(None);
    };
    let input: Vec<Message> = serde_json::from_str(&input)?;
    Ok(input
        .into_iter()
        .find(|saved| saved.id() == message && saved.role() == Role::User)
        .map(|message| RewindTarget {
            run,
            run_rowid,
            sequence: 0,
            message,
        }))
}

/// Where a summary-bounded read starts: the run holding the coverage target and its sequence.
struct Resume {
    run: String,
    run_rowid: i64,
    sequence: i64,
}

struct SummaryTarget {
    summary: MessageId,
    covered_up_to: MessageId,
    resume: Resume,
}

/// Finds the newest summary in context whose coverage target appears earlier in that context.
fn find_summary_target(
    transaction: &Transaction<'_>,
    project: Option<ProjectId>,
    seat: SeatId,
    start: i64,
) -> Result<Option<SummaryTarget>, StoreError> {
    let project = project.map(|project| project.to_string());
    let seat = seat.to_string();
    let transcript_start = start.max(0);
    let mut candidates = transaction.prepare(
        "SELECT r.rowid,t.sequence,t.message_json FROM transcripts t
           JOIN runs r ON r.id=t.run_id
          WHERE r.project_id IS ?1 AND r.seat_id=?2 AND r.state IN ('completed','failed','cancelled','interrupted')
            AND NOT r.rewound AND NOT t.rewound
            AND (?3 >= 0 OR r.rowid >= -?3) AND t.id>=?4
            AND instr(t.message_json, '\"covered_up_to\":')>0
          ORDER BY r.rowid DESC, t.sequence DESC",
    )?;
    let mut target = transaction.prepare(
        "SELECT r.id,r.rowid,t.sequence FROM transcripts t
           JOIN runs r ON r.id=t.run_id
          WHERE r.project_id IS ?1 AND r.seat_id=?2 AND r.state IN ('completed','failed','cancelled','interrupted')
            AND NOT r.rewound AND NOT t.rewound
            AND (?3 >= 0 OR r.rowid >= -?3) AND t.id>=?4
            AND t.message_id=?5 AND (r.rowid,t.sequence) < (?6,?7)
          ORDER BY r.rowid DESC, t.sequence DESC LIMIT 1",
    )?;
    let mut rows = candidates.query(params![project, seat, start, transcript_start])?;
    while let Some(row) = rows.next()? {
        let (summary_rowid, summary_sequence): (i64, i64) = (row.get(0)?, row.get(1)?);
        let summary: Message = serde_json::from_str(&row.get::<_, String>(2)?)?;
        let Some(covered_up_to) = summary.covered_up_to() else {
            continue;
        };
        let found = target
            .query_row(
                params![
                    project,
                    seat,
                    start,
                    transcript_start,
                    covered_up_to.to_string(),
                    summary_rowid,
                    summary_sequence
                ],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?;
        if let Some((run, run_rowid, sequence)) = found {
            return Ok(Some(SummaryTarget {
                summary: summary.id(),
                covered_up_to,
                resume: Resume {
                    run,
                    run_rowid,
                    sequence,
                },
            }));
        }
    }
    Ok(None)
}

/// Reads finished runs in context oldest first, including failed, cancelled and interrupted
/// ones so the next turn sees the effects they confirmed, decoding each row as it is read. A task's saved
/// input joins the history with its first run still in context unless the context start fell
/// inside that run. `resume` skips runs and rows before the coverage target, and the input the
/// summary already covers. The flag marks a run that was stopped and whose work no later run took
/// up, so what it was asked no longer stands; an interrupting correction continues its work.
fn read_chat_history(
    transaction: &Transaction<'_>,
    project: Option<ProjectId>,
    seat: SeatId,
    start: i64,
    resume: Option<&Resume>,
) -> Result<Vec<ChatHistory>, StoreError> {
    let project = project.map(|project| project.to_string());
    let seat = seat.to_string();
    let transcript_start = start.max(0);
    let mut runs = transaction.prepare(
        "SELECT r.id,
                CASE WHEN NOT EXISTS(SELECT 1 FROM transcripts prior
                                      WHERE prior.run_id=r.id AND prior.id<?3)
                      AND NOT EXISTS(SELECT 1 FROM runs earlier
                                      WHERE earlier.task_id=r.task_id
                                        AND earlier.project_id IS r.project_id
                                        AND earlier.seat_id=r.seat_id
                                        AND earlier.state IN ('completed','failed','cancelled','interrupted')
                                        AND NOT earlier.rewound
                                        AND earlier.rowid<r.rowid
                                        AND (?3 >= 0 OR earlier.rowid >= -?3))
                     THEN t.input_json END,
                r.state='cancelled' AND NOT EXISTS(SELECT 1 FROM runs later
                                                    WHERE later.task_id=r.task_id
                                                      AND later.rowid>r.rowid AND NOT later.rewound)
           FROM runs r
           LEFT JOIN tasks t ON t.id=r.task_id AND t.project_id=r.project_id
          WHERE r.project_id IS ?1 AND r.seat_id=?2 AND NOT r.rewound
            AND r.state IN ('completed','failed','cancelled','interrupted')
            AND (?3 >= 0 OR r.rowid >= -?3) AND r.rowid >= ?4
          ORDER BY r.rowid",
    )?;
    let mut transcripts = transaction.prepare(
        "SELECT sequence,message_json FROM transcripts
          WHERE run_id=?1 AND NOT rewound AND id>=?2 AND sequence>=?3 ORDER BY sequence",
    )?;
    let first_rowid = resume.map_or(0, |resume| resume.run_rowid);
    let mut history = Vec::new();
    let mut rows = runs.query(params![project, seat, start, first_rowid])?;
    while let Some(row) = rows.next()? {
        let run_id: String = row.get(0)?;
        // The target run's task input precedes the target, so the summary already covers it.
        let target = resume.filter(|resume| resume.run == run_id);
        let input = row
            .get::<_, Option<String>>(1)?
            .filter(|_| target.is_none())
            .as_deref()
            .map(serde_json::from_str)
            .transpose()?;
        let from_sequence = target.map_or(0, |target| target.sequence);
        let run: RunId = parse_id(&run_id)?;
        let mut records = Vec::new();
        let mut messages = transcripts.query(params![run_id, transcript_start, from_sequence])?;
        while let Some(message) = messages.next()? {
            let sequence: i64 = message.get(0)?;
            records.push(TranscriptRecord {
                run,
                sequence: u64::try_from(sequence).map_err(|source| {
                    StoreError::caused(
                        StoreError::Persistence(crate::PersistenceError::MalformedRecord),
                        source,
                    )
                })?,
                message: serde_json::from_str(&message.get::<_, String>(1)?)?,
                committed_at: None,
            });
        }
        history.push((input, records, row.get(2)?));
    }
    Ok(history)
}
