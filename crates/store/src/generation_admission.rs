use super::{Message, NewRun, RunContext, Store, StoreError, TransactionBehavior, WakeId, params};
use hull_core::RunTarget;
use rusqlite::OptionalExtension;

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
    /// Atomically starts a run with any wake delivery, saved-message consumption and initial turn,
    /// followed by the notices its seat has not seen yet.
    ///
    /// # Errors
    /// Returns a typed validation/database error when the run cannot be admitted.
    pub fn admit_generate(
        &self,
        run: &NewRun,
        options: GenerateAdmissionOptions<'_>,
    ) -> Result<RunContext, StoreError> {
        let GenerateAdmissionOptions {
            wake,
            initial_user_turn,
            pending_message,
        } = options;
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let continued = pending_message
                .map(|pending| {
                    consume_pending_message(&transaction, run, pending, initial_user_turn)
                })
                .transpose()?;
            if let RunTarget::Project { task, .. } = run.target {
                // Only a new user turn can retry failed or interrupted work on the same task.
                if wake.is_none() && pending_message.is_none()
                    && initial_user_turn.is_some_and(|m| m.role() == hull_core::Role::User && m.sender_label().is_none())
                {
                    transaction.execute(
                        "UPDATE tasks SET state='pending',revision=revision+1
                         WHERE id=?1 AND state='cancelled' AND cancellation_revision IS NULL
                             AND outcome_revision IS NULL AND reply_message_id IS NULL AND reply IS NULL
                             AND (SELECT state FROM runs WHERE task_id=?1 ORDER BY started_at DESC,rowid DESC LIMIT 1)
                                 IN ('failed','interrupted')",
                        [task.to_string()],
                    )?;
                }
                crate::chat_reset::apply_chat_reset(&transaction, run.seat, run.id, task)?;
            }
            let context = super::runs::begin_run_in_transaction(&transaction, run)?;
            if let Some((source_run, answer)) = continued {
                transaction.execute(
                    "UPDATE runs SET continues_run=?2,answer_context=?3 WHERE id=?1",
                    params![run.id.to_string(), source_run, answer],
                )?;
            }
            // A turn started by a wake or another seat's message serves the request; a user's own
            // does not.
            if let Some(task) = context.task()
                && (wake.is_some()
                    || pending_message.is_some_and(|message| {
                        !message.typed_by_user()
                    }))
            {
                crate::requests::start(&transaction, task)?;
            }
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
                transaction.execute(
                    "UPDATE runs SET continues_run=wake.source_run_id,
                         answer_context=CASE WHEN wake.decision_id IS NOT NULL
                             THEN wake.continuation_context END
                     FROM wake_intents wake WHERE runs.id=?1 AND wake.id=?2",
                    params![run.id.to_string(), wake.to_string()],
                )?;
            }
            if let Some(message) = initial_user_turn {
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
            admit_notices(&transaction, &context)?;
            transaction.commit()?;
            Ok(context)
        })
    }
}

/// Moves the seat's waiting notices, and an urgent one for this task, into the new run unless an
/// earlier run still shows them.
fn admit_notices(
    transaction: &rusqlite::Transaction<'_>,
    context: &RunContext,
) -> Result<(), StoreError> {
    let notices = {
        let mut statement = transaction.prepare(
            "SELECT id,message_json FROM pending_messages
             WHERE seat_id=?1 AND is_notice=1 AND (task_id IS NULL OR task_id IS ?2)
             ORDER BY created_at,rowid",
        )?;
        let rows = statement.query_map(
            params![
                context.owner.to_string(),
                context.task().map(|task| task.to_string())
            ],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
        )?;
        rows.collect::<Result<Vec<_>, _>>()?
    };
    let shown_from = crate::chat_reset::shown_from(transaction, context.owner)?;
    for (id, json) in notices {
        let shown: bool = transaction.query_row(
            "SELECT EXISTS(SELECT 1 FROM transcripts t JOIN runs r ON r.id=t.run_id WHERE t.message_id=?1 AND r.seat_id=?2 AND NOT r.rewound AND NOT t.rewound AND (?3<0 OR t.id>=?3) AND (?3>=0 OR r.rowid>=-?3))",
            params![id, context.owner.to_string(), shown_from],
            |row| row.get(0),
        )?;
        if !shown {
            let notice: Message = serde_json::from_str(&json)?;
            crate::transcript::insert_transcript(
                transaction,
                context,
                hull_core::AttemptId::FIRST,
                &notice,
            )?;
        }
        transaction.execute("DELETE FROM pending_messages WHERE id=?1", [id])?;
    }
    Ok(())
}

/// Consumes exactly the pinned message in the run-start transaction; any error rolls it back.
fn consume_pending_message(
    transaction: &rusqlite::Transaction<'_>,
    run: &NewRun,
    pending: &crate::PendingMessage,
    initial_user_turn: Option<&Message>,
) -> Result<(Option<String>, Option<String>), StoreError> {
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
    transaction
        .query_row(
            "DELETE FROM pending_messages WHERE id=?1 AND seat_id=?2
             RETURNING continues_run,CASE WHEN decision_id IS NOT NULL THEN context END",
            params![pending.id.to_string(), pending.seat.to_string()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?
        .ok_or(StoreError::Run(crate::RunErrorKind::InvalidTransition))
}
