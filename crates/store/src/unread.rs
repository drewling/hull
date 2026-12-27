//! Replies to the user that they have not seen: which chats have one, and whether the request
//! behind it is done.

use crate::{Store, StoreError, parse_id};
use hull_core::{RunContext, RunState, SeatId, UnreadChat};
use rusqlite::{Transaction, params};

/// Marks the seat's chat unread when an ending run answered the user; one that completed without
/// saving a reply did not. Hull chat always does. A seat does when the user's own message started
/// or joined the run, or the run continues such a request; work between teammates does not. A
/// stopped or interrupted run answers no one.
pub(crate) fn mark_reply(
    transaction: &Transaction<'_>,
    context: &RunContext,
    state: RunState,
) -> Result<(), StoreError> {
    let reply = match state {
        RunState::Completed => "reply",
        RunState::Failed => "failed",
        RunState::Running | RunState::Cancelled | RunState::Interrupted => return Ok(()),
    };
    if state == RunState::Completed
        && crate::seat_view::newest_reply(transaction, context.run)?.is_none()
    {
        return Ok(());
    }
    transaction.execute(
        "WITH RECURSIVE served(requester,origin) AS (
             SELECT requester_seat,parent FROM tasks WHERE id=?4
             UNION
             SELECT tasks.requester_seat,tasks.parent FROM served
                 JOIN tasks ON tasks.id=served.origin AND tasks.owner=?1)
         UPDATE seats SET unread_reply=?2 WHERE id=?1 AND (project_id IS NULL
             OR EXISTS(SELECT 1 FROM served WHERE requester IS NULL)
             OR EXISTS(SELECT 1 FROM runs WHERE id=?3 AND user_joined=1))",
        params![
            context.owner.to_string(),
            reply,
            context.run.to_string(),
            context.task().map(|task| task.to_string())
        ],
    )?;
    Ok(())
}

impl Store {
    /// Every chat with an unseen reply. Its request is done once the seat is not running, no
    /// message or wake waits for it, none of the work it sent still owes it an answer and no
    /// question of its own is open. A failure is reported as soon as the seat stops.
    ///
    /// # Errors
    /// Returns an error if the read fails or a stored ID is malformed.
    pub fn unread_chats(&self) -> Result<Vec<UnreadChat>, StoreError> {
        self.with_connection(|connection| {
            let mut statement = connection.prepare(
                "SELECT s.id,s.project_id,s.unread_reply='failed',
                    NOT EXISTS(SELECT 1 FROM runs WHERE seat_id=s.id AND state='running')
                    AND NOT EXISTS(SELECT 1 FROM commands JOIN runs ON runs.id=run_id
                        WHERE runs.seat_id=s.id AND running)
                    AND NOT EXISTS(SELECT 1 FROM wake_intents
                        WHERE target_seat=s.id AND state='pending' AND stop_reason IS NULL)
                    AND (s.unread_reply='failed' OR (
                        NOT EXISTS(SELECT 1 FROM pending_messages WHERE seat_id=s.id AND is_notice=0)
                        AND NOT EXISTS(SELECT 1 FROM tasks WHERE requester_seat=s.id AND owner<>s.id
                            AND status IN ('waiting','working') AND blocked_reason IS NULL)
                        AND NOT EXISTS(SELECT 1 FROM decisions
                            WHERE requester_seat_id=s.id AND state='open')))
                 FROM seats s WHERE s.unread_reply IS NOT NULL",
            )?;
            let rows = statement.query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, Option<String>>(1)?,
                    row.get(2)?,
                    row.get(3)?,
                ))
            })?;
            rows.map(|row| {
                let (seat, project, failed, done) = row?;
                Ok(UnreadChat {
                    project: project.as_deref().map(parse_id).transpose()?,
                    seat: parse_id(&seat)?,
                    failed,
                    done,
                })
            })
            .collect()
        })
    }

    /// Marks a chat answered beside its running turn. An unseen failure still says so.
    ///
    /// # Errors
    /// Returns an error if the write fails.
    pub fn mark_side_reply(&self, seat: SeatId) -> Result<(), StoreError> {
        self.with_connection(|connection| {
            connection.execute(
                "UPDATE seats SET unread_reply=COALESCE(unread_reply,'reply') WHERE id=?1",
                [seat.to_string()],
            )?;
            Ok(())
        })
    }

    /// The user has seen this seat's chat.
    ///
    /// # Errors
    /// Returns an error if the write fails.
    pub fn mark_chat_seen(&self, seat: SeatId) -> Result<(), StoreError> {
        self.with_connection(|connection| {
            connection.execute(
                "UPDATE seats SET unread_reply=NULL WHERE id=?1",
                [seat.to_string()],
            )?;
            Ok(())
        })
    }
}
