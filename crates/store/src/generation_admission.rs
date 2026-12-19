use super::{Message, NewRun, RunContext, Store, StoreError, TransactionBehavior, WakeId, params};
use hull_core::RunTarget;

/// Optional inputs persisted as part of the Generate admission transaction.
#[derive(Clone, Copy, Debug, Default)]
pub struct GenerateAdmissionOptions<'a> {
    /// A pending wake delivered exactly once with this run, and the continuation context the
    /// caller dispatched, which must still match the stored wake.
    pub wake: Option<(WakeId, Option<&'a str>)>,
    pub initial_user_turn: Option<&'a Message>,
    /// A saved seat message consumed atomically with its first admitted turn.
    pub pending_message: Option<&'a crate::PendingMessage>,
}

impl Store {
    /// Atomically starts a run with any wake delivery, saved-message consumption and initial turn.
    ///
    /// # Errors
    /// Returns a typed validation/database error when the run cannot be admitted.
    pub fn admit_generate(
        &self,
        run: &NewRun,
        options: GenerateAdmissionOptions<'_>,
    ) -> Result<RunContext, StoreError> {
        self.admit_generate_with_notices(run, options)
            .map(|(context, _)| context)
    }

    /// Starts a run and returns notices consumed with admission for its model context.
    ///
    /// # Errors
    /// Returns a validation or persistence error if admission cannot be committed.
    pub fn admit_generate_with_notices(
        &self,
        run: &NewRun,
        options: GenerateAdmissionOptions<'_>,
    ) -> Result<(RunContext, Vec<Message>), StoreError> {
        let GenerateAdmissionOptions {
            wake,
            initial_user_turn,
            pending_message,
        } = options;
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let initial_notice = if let Some(pending) = pending_message {
                transaction.query_row(
                    "SELECT EXISTS(SELECT 1 FROM pending_messages WHERE id=?1 AND is_notice=1)",
                    [pending.id.to_string()], |row| row.get::<_, bool>(0),
                )?
            } else {
                false
            };
            if let Some(pending) = pending_message {
                consume_pending_message(&transaction, run, pending, initial_user_turn)?;
            }
            if let RunTarget::Project { task, .. } = run.target {
                crate::chat_reset::apply_chat_reset(&transaction, run.seat, run.id, task)?;
            }
            let initial_already_visible = if let Some(pending) = pending_message.filter(|_| initial_notice) {
                transaction.query_row(
                    "SELECT EXISTS(SELECT 1 FROM transcripts t JOIN runs r ON r.id=t.run_id WHERE t.message_id=?1 AND r.seat_id=?2 AND NOT r.rewound AND NOT t.rewound AND (?3<0 OR t.id>=?3) AND (?3>=0 OR r.rowid>=-?3))",
                    params![pending.id.to_string(), run.seat.to_string(), crate::chat_reset::shown_from(&transaction, run.seat)?], |row| row.get::<_, bool>(0),
                )?
            } else {
                false
            };
            let context = super::runs::begin_run_in_transaction(&transaction, run)?;
            if let Some((wake, context)) = wake {
                let delivered = transaction.execute(
                    "UPDATE wake_intents SET state='delivered', delivered_run_id=?2, attempts=attempts+1
                     WHERE id=?1 AND state='pending' AND stop_reason IS NULL
                       AND (next_attempt_at IS NULL OR next_attempt_at<=?3)
                       AND continuation_context IS ?4",
                    params![
                        wake.to_string(),
                        run.id.to_string(),
                        hull_core::Timestamp::now().to_string(),
                        context
                    ],
                )?;
                if delivered != 1 {
                    return Err(StoreError::Run(crate::RunErrorKind::WakeNotEligible));
                }
            }
            if let Some(message) = initial_user_turn && !initial_already_visible {
                transaction.execute(
                    "INSERT INTO transcripts(run_id,sequence,attempt,message_id,created_at,message_json)
                     VALUES(?1,1,1,?2,?3,?4)",
                    params![
                        run.id.to_string(),
                        message.id().to_string(),
                        crate::seat_view::timestamp_text(hull_core::Timestamp::now()),
                        serde_json::to_string(message)?,
                    ],
                )?;
            }
            let notices = {
                let task = match run.target {
                    RunTarget::Project { task, .. } => Some(task.to_string()),
                    RunTarget::Host => None,
                };
                let mut statement = transaction.prepare(
                    "SELECT id,message_json FROM pending_messages
                     WHERE seat_id=?1 AND is_notice=1 AND (task_id IS NULL OR task_id IS ?2)
                     ORDER BY created_at,rowid",
                )?;
                let rows = statement.query_map(params![run.seat.to_string(), task], |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
                })?;
                rows.collect::<Result<Vec<_>, _>>()?
            };
            let mut admitted_notices = Vec::with_capacity(notices.len());
            for (id, json) in notices {
                let message: Message = serde_json::from_str(&json)?;
                let visible: bool = transaction.query_row(
                    "SELECT EXISTS(SELECT 1 FROM transcripts t JOIN runs r ON r.id=t.run_id WHERE t.message_id=?1 AND r.seat_id=?2 AND NOT r.rewound AND NOT t.rewound AND (?3<0 OR t.id>=?3) AND (?3>=0 OR r.rowid>=-?3))",
                    params![id, run.seat.to_string(), crate::chat_reset::shown_from(&transaction, run.seat)?], |row| row.get(0),
                )?;
                if !visible {
                    crate::transcript::insert_transcript(&transaction, &context, hull_core::AttemptId::FIRST, &message)?;
                    admitted_notices.push(message);
                }
                transaction.execute("DELETE FROM pending_messages WHERE id=?1 AND is_notice=1", [id])?;
            }
            transaction.commit()?;
            Ok((context, admitted_notices))
        })
    }
}

/// Consumes exactly the pinned message in the run-start transaction; any error rolls it back.
fn consume_pending_message(
    transaction: &rusqlite::Transaction<'_>,
    run: &NewRun,
    pending: &crate::PendingMessage,
    initial_user_turn: Option<&Message>,
) -> Result<(), StoreError> {
    let project_task = match run.target {
        RunTarget::Project { project, task } => Some((project, task)),
        RunTarget::Host => None,
    };
    if pending.seat != run.seat
        || pending.work != project_task
        || initial_user_turn.is_none_or(|message| message.id() != pending.id)
        // Typed claims and superseded ambiguous rows must not race generic recovery.
        || !crate::pending_messages::pending_matches_triage_claim(transaction, pending)?
    {
        return Err(StoreError::Run(crate::RunErrorKind::InvalidTransition));
    }
    let changed = transaction.execute(
        "DELETE FROM pending_messages WHERE id=?1 AND seat_id=?2",
        params![pending.id.to_string(), pending.seat.to_string()],
    )?;
    if changed != 1 {
        return Err(StoreError::Run(crate::RunErrorKind::InvalidTransition));
    }
    Ok(())
}
