//! Fresh starts that a seat, its lead or Hull chat asked for. The request is saved and takes
//! effect when the seat starts its next separate task; the earlier chat stays visible.

use super::{ProjectId, RunId, SeatId, Store, StoreError, Timestamp, timestamp_text};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};

impl Store {
    /// Saves a request to start `seat` fresh, replacing one that has not taken effect yet.
    ///
    /// # Errors
    /// Returns an error if `seat` is not in `project` or the requesting run is no longer live.
    pub fn request_chat_reset(
        &self,
        project: ProjectId,
        seat: SeatId,
        (run, requester): (RunId, SeatId),
        reason: &str,
    ) -> Result<(), StoreError> {
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            crate::runs::validate_live_message_sender(&transaction, run, requester)?;
            crate::validate_project_seat(&transaction, project, seat)?;
            drop_waiting_reset(&transaction, seat)?;
            transaction.execute(
                "INSERT INTO chat_resets(seat_id,requested_by,requester_name,reason,requested_at)
                 SELECT ?1,id,name,?3,?4 FROM seats WHERE id=?2",
                params![
                    seat.to_string(),
                    requester.to_string(),
                    reason,
                    timestamp_text(Timestamp::now())
                ],
            )?;
            transaction.commit()?;
            Ok(())
        })
    }

    /// Whether `run` started its seat's chat fresh.
    ///
    /// # Errors
    /// Returns an error if the read fails.
    pub fn starts_fresh(&self, run: RunId) -> Result<bool, StoreError> {
        self.with_connection(|connection| {
            Ok(connection.query_row(
                "SELECT EXISTS(SELECT 1 FROM chat_resets WHERE first_run=?1)",
                [run.to_string()],
                |row| row.get(0),
            )?)
        })
    }
}

/// Applies a saved request as `run` is about to start `task`. It keeps
/// waiting while the seat still needs its chat: `task` was started before or brings back an
/// answer, the seat is waiting on the user or a teammate, or it owes an answer to earlier work.
pub(crate) fn apply_chat_reset(
    connection: &Connection,
    seat: SeatId,
    run: RunId,
    task: hull_core::TaskId,
) -> Result<(), StoreError> {
    let reset: Option<i64> = connection
        .query_row(
            "SELECT id FROM chat_resets
             WHERE seat_id=?1 AND first_run IS NULL
                 AND NOT EXISTS(SELECT 1 FROM runs WHERE task_id=?2)
                 AND NOT EXISTS(SELECT 1 FROM tasks WHERE id=?2
                     AND (reply_message_id IS NOT NULL OR requester_seat IS NOT NULL AND status IS NULL))
                 AND NOT EXISTS(SELECT 1 FROM decisions WHERE requester_seat_id=?1 AND state='open')
                 AND NOT EXISTS(SELECT 1 FROM commands JOIN runs ON runs.id=run_id
                     WHERE runs.seat_id=?1 AND running)
                 AND NOT EXISTS(SELECT 1 FROM pending_messages
                     WHERE seat_id=?1 AND context IS NOT NULL AND claimed_run IS NULL)
                 AND NOT EXISTS(SELECT 1 FROM wake_intents
                     WHERE target_seat=?1 AND state='pending' AND stop_reason IS NULL)
                 AND NOT EXISTS(SELECT 1 FROM tasks WHERE state='pending' AND status IN ('waiting','working') AND id<>?2
                     AND COALESCE((SELECT state FROM runs WHERE task_id=tasks.id
                         ORDER BY started_at DESC,rowid DESC LIMIT 1),'') NOT IN ('cancelled','interrupted')
                     AND (requester_seat=?1 OR owner=?1 AND EXISTS(
                         SELECT 1 FROM runs WHERE task_id=tasks.id AND state='completed')))",
            params![seat.to_string(), task.to_string()],
            |row| row.get(0),
        )
        .optional()?;
    let Some(reset) = reset else {
        return Ok(());
    };
    let shown_from = shown_from(connection, seat)?;
    connection.execute(
        "UPDATE seats SET context_start_id=-(SELECT COALESCE(MAX(rowid),0)+1 FROM runs)
          WHERE id=?1",
        [seat.to_string()],
    )?;
    connection.execute(
        "UPDATE chat_resets SET first_run=?2,shown_from=?3,
             context_start=(SELECT context_start_id FROM seats WHERE id=seat_id) WHERE id=?1",
        params![reset, run.to_string(), shown_from],
    )?;
    crate::usage::forget_context_readings(connection, seat)
}

/// A chat the user clears is already fresh, so a request that was still waiting goes with it.
pub(crate) fn drop_waiting_reset(connection: &Connection, seat: SeatId) -> Result<(), StoreError> {
    connection.execute(
        "DELETE FROM chat_resets WHERE seat_id=?1 AND first_run IS NULL",
        [seat.to_string()],
    )?;
    Ok(())
}

/// Where the chat the user sees begins. A fresh start moves only what the seat reads.
pub(crate) fn shown_from(connection: &Connection, seat: SeatId) -> Result<i64, StoreError> {
    Ok(connection.query_row(
        "SELECT COALESCE((SELECT shown_from FROM chat_resets
                           WHERE seat_id=seats.id AND context_start=context_start_id
                           ORDER BY id DESC LIMIT 1),context_start_id)
           FROM seats WHERE id=?1",
        [seat.to_string()],
        |row| row.get(0),
    )?)
}

/// Where the seat's chat begins again when it goes back to `run_rowid`, before its newest fresh
/// start: the fresh start before that run, or else where the visible chat begins.
pub(crate) fn start_before(
    connection: &Connection,
    seat: SeatId,
    run_rowid: i64,
) -> Result<i64, StoreError> {
    let shown_from = shown_from(connection, seat)?;
    Ok(connection
        .query_row(
            "SELECT context_start FROM chat_resets
             WHERE seat_id=?1 AND shown_from=?2 AND -context_start<=?3
             ORDER BY id DESC LIMIT 1",
            params![seat.to_string(), shown_from, run_rowid],
            |row| row.get(0),
        )
        .optional()?
        .unwrap_or(shown_from))
}
