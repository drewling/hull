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
        let GenerateAdmissionOptions {
            wake,
            initial_user_turn,
            pending_message,
        } = options;
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some(pending) = pending_message {
                consume_pending_message(&transaction, run, pending, initial_user_turn)?;
            }
            if let RunTarget::Project { task, .. } = run.target {
                crate::chat_reset::apply_chat_reset(&transaction, run.seat, run.id, task)?;
            }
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
            transaction.commit()?;
            Ok(context)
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
    if pending.seat == hull_core::SeatId::HULL_LEAD
        && pending.from_seat != pending.seat
        && let Some(initial) = initial_user_turn
    {
        // Recheck the whole group under the admission lock. A stopped turn consumes nothing.
        let invalid = || StoreError::Run(crate::RunErrorKind::InvalidTransition);
        let (reply, siblings) =
            crate::pending_messages::hull_reply(transaction, pending.id, initial)?
                .ok_or_else(invalid)?;
        if &reply != initial {
            return Err(invalid());
        }
        for sibling in siblings {
            transaction.execute(
                "DELETE FROM pending_messages WHERE id=?1 AND seat_id=?2",
                params![sibling, pending.seat.to_string()],
            )?;
        }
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
