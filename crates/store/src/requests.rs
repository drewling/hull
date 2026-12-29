//! The record of a request between seats: a `tasks` row with a `status`.
//!
//! `requester_seat` sent it, `owner` answers it, and `parent` is the work it was sent for. The
//! status is `waiting`, `working` (a running turn serves it), `answered`, `failed` or `stopped`,
//! and changes in the transaction that causes it. `reply` is the answer; `reply_message_id` is
//! set with the message that delivers it, so it is delivered once.
use crate::{Store, StoreError, parse_id};
use hull_core::{ProjectId, RunId, RunState, SeatId, TaskId};
use rusqlite::{Connection, Transaction, params};

/// Whether something will still continue the work of the task aliased `$task`: a request sent for
/// it, or its answer on the way, a seat's message no turn has read, a command whose result its run has
/// not read, or an open question.
macro_rules! held {
    ($task:literal) => {
        concat!(
            "(EXISTS(SELECT 1 FROM tasks child WHERE child.parent=",
            $task,
            " AND (child.status IN ('waiting','working')
                  OR child.reply IS NOT NULL AND child.reply_message_id IS NULL))
              OR ",
            crate::requests::own_hold!($task),
            ")"
        )
    };
}
/// [`held!`] without the requests sent for the task. A message a turn will read holds it, as does
/// an interrupting notice, but not one the user typed.
macro_rules! own_hold {
    ($task:literal) => {
        concat!(
            "(EXISTS(SELECT 1 FROM pending_messages WHERE task_id=",
            $task,
            " AND claimed_run IS NULL AND (message_json IS NULL OR is_notice=1 OR context IS NOT NULL))
              OR EXISTS(SELECT 1 FROM commands WHERE running AND task_id=",
            $task,
            ")
              OR EXISTS(SELECT 1 FROM decisions JOIN runs asked ON asked.id=source_run_id
                  WHERE asked.task_id=",
            $task,
            " AND decisions.state='open'))"
        )
    };
}
/// Whether the work of the `tasks` row aliased `$task` is owed but not being run: a waiting
/// request, or an assignment nobody asked for an answer to that no turn has started.
macro_rules! unstarted {
    ($task:literal) => {
        concat!(
            "(",
            $task,
            ".status='waiting' OR ",
            $task,
            ".status IS NULL AND ",
            $task,
            ".owner IS NOT NULL AND ",
            $task,
            ".state='pending' AND NOT EXISTS(SELECT 1 FROM runs WHERE task_id=",
            $task,
            ".id))"
        )
    };
}
pub(crate) use {held, own_hold, unstarted};

/// An answer that no message has delivered yet.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OwedReply {
    pub request: TaskId,
    /// The project of the seat that answers.
    pub project: ProjectId,
    pub from: SeatId,
    pub to: SeatId,
    /// The requester's work the answer resumes.
    pub resumes: Option<(ProjectId, TaskId)>,
    /// What was asked.
    pub text: String,
    pub reply: String,
    /// How many requests the run that answered this one settled with the same answer.
    pub settled_together: u32,
}

/// A request a Stop ended without an answer.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct StoppedRequest {
    pub owner: SeatId,
    pub requester: SeatId,
    pub requester_project: Option<ProjectId>,
    pub asked: String,
}

pub(crate) fn is_held(connection: &Connection, task: TaskId) -> Result<bool, StoreError> {
    Ok(
        connection.query_row(concat!("SELECT ", held!("?1")), [task.to_string()], |row| {
            row.get(0)
        })?,
    )
}

/// A turn is about to serve `task`.
pub(crate) fn start(transaction: &Transaction<'_>, task: TaskId) -> Result<(), StoreError> {
    transaction.execute(
        "UPDATE tasks SET status='working' WHERE id=?1 AND status='waiting'",
        [task.to_string()],
    )?;
    Ok(())
}

/// Tells the requester that the work it asked for failed, so it can report the blocker or act on
/// the saved progress.
fn failure_text(error: Option<&str>) -> String {
    let reason = error
        .unwrap_or("no reason was recorded")
        .trim_end_matches('.');
    format!(
        "The work failed before it finished: {reason}. Its completed actions are kept and it will not retry by itself."
    )
}

/// Gives every request `seat`'s ended run was serving its next status, and its answer if it has
/// one. Everything the run read must already be settled.
pub(crate) fn end_run(
    transaction: &Transaction<'_>,
    run: RunId,
    seat: SeatId,
    state: RunState,
    error: Option<&str>,
) -> Result<(), StoreError> {
    let working = {
        let mut statement =
            transaction.prepare("SELECT id FROM tasks WHERE owner=?1 AND status='working'")?;
        let rows = statement.query_map([seat.to_string()], |row| row.get::<_, String>(0))?;
        rows.collect::<Result<Vec<_>, _>>()?
    };
    for task in working {
        let sql = match state {
            RunState::Completed => concat!(
                "UPDATE tasks SET reply=CASE WHEN ",
                held!("tasks.id"),
                " THEN NULL ELSE COALESCE((SELECT text FROM run_final_replies WHERE run_id=?2),
                      outcome_result) END WHERE id=?1 AND ?3 IS NULL"
            ),
            // A change from the requester that no turn has read yet keeps the request waiting for
            // the turn that reads it.
            RunState::Failed => {
                "UPDATE tasks SET reply=CASE WHEN EXISTS(SELECT 1 FROM pending_messages
                     WHERE task_id=tasks.id AND claimed_run IS NULL AND from_seat=tasks.requester_seat
                         AND id IS NOT json_extract(tasks.input_json,'$[0].id'))
                     THEN NULL ELSE ?3 END
                 WHERE id=?1 AND ?2 IS NOT NULL"
            }
            RunState::Running | RunState::Cancelled | RunState::Interrupted => {
                "UPDATE tasks SET reply=NULL WHERE id=?1 AND ?2 IS NOT NULL AND ?3 IS NULL"
            }
        };
        let failure = (state == RunState::Failed).then(|| failure_text(error));
        transaction.execute(sql, params![task, run.to_string(), failure])?;
        let next = match state {
            RunState::Completed => concat!(
                "UPDATE tasks SET status=CASE WHEN reply IS NOT NULL THEN 'answered'
                     WHEN ",
                held!("tasks.id"),
                " THEN 'waiting' ELSE 'stopped' END WHERE id=?1"
            ),
            RunState::Failed => {
                "UPDATE tasks SET status=CASE WHEN reply IS NOT NULL THEN 'failed'
                     ELSE 'waiting' END WHERE id=?1"
            }
            RunState::Running | RunState::Cancelled | RunState::Interrupted => concat!(
                "UPDATE tasks SET status=CASE WHEN ",
                own_hold!("tasks.id"),
                " THEN 'waiting' ELSE 'stopped' END WHERE id=?1"
            ),
        };
        transaction.execute(next, [&task])?;
        crate::runs::close_ended_task(transaction, parse_id(&task)?)?;
    }
    Ok(())
}

/// The last ended run that served the `tasks` row aliased `$task`: its own, or one it joined.
macro_rules! answering_run {
    ($task:literal) => {
        concat!(
            "(SELECT run.rowid FROM runs run WHERE run.seat_id=",
            $task,
            ".owner AND run.state IN ('completed','failed')
                 AND (run.task_id=",
            $task,
            ".id OR run.id IN (SELECT run_id FROM transcripts
                     WHERE message_id=json_extract(",
            $task,
            ".input_json,'$[0].id'))) ORDER BY run.rowid DESC LIMIT 1)"
        )
    };
}

impl Store {
    /// Answers no message has delivered yet, to requesters that still exist. A restart between
    /// ending a run and sending its answer leaves them here.
    ///
    /// # Errors
    /// Returns an error if the read fails or a stored ID is malformed.
    pub fn owed_replies(&self) -> Result<Vec<OwedReply>, StoreError> {
        self.with_connection(|connection| {
            let mut statement = connection.prepare(concat!(
                "SELECT request.id,request.project_id,request.owner,request.requester_seat,
                     parent.project_id,parent.id,request.outcome,request.reply,
                     (SELECT COUNT(*) FROM tasks other WHERE other.owner=request.owner
                         AND other.requester_seat IS NOT NULL AND other.reply=request.reply
                         AND ",
                answering_run!("other"),
                "=",
                answering_run!("request"),
                ")
                 FROM tasks request
                 JOIN seats ON seats.id=request.requester_seat
                 -- The work it was sent for, or else what its sender's turn was doing.
                 LEFT JOIN runs sent ON sent.id=request.requester_run
                     AND sent.seat_id=request.requester_seat
                 LEFT JOIN tasks holder ON holder.id=request.parent
                     AND holder.owner=request.requester_seat
                 LEFT JOIN tasks parent ON parent.id=COALESCE(holder.id,CASE
                         WHEN sent.state NOT IN ('cancelled','interrupted') THEN sent.task_id END)
                     AND parent.owner=request.requester_seat AND parent.state<>'cancelled'
                 WHERE request.reply IS NOT NULL AND request.reply_message_id IS NULL
                 ORDER BY request.rowid"
            ))?;
            let mut rows = statement.query([])?;
            let mut owed = Vec::new();
            while let Some(row) = rows.next()? {
                let resumes = match (
                    row.get::<_, Option<String>>(4)?,
                    row.get::<_, Option<String>>(5)?,
                ) {
                    (Some(project), Some(task)) => Some((parse_id(&project)?, parse_id(&task)?)),
                    _ => None,
                };
                owed.push(OwedReply {
                    request: parse_id(&row.get::<_, String>(0)?)?,
                    project: parse_id(&row.get::<_, String>(1)?)?,
                    from: parse_id(&row.get::<_, String>(2)?)?,
                    to: parse_id(&row.get::<_, String>(3)?)?,
                    resumes,
                    text: row.get(6)?,
                    reply: row.get(7)?,
                    settled_together: row.get(8)?,
                });
            }
            Ok(owed)
        })
    }

    /// Whether `seat` has a turn working for `requester`.
    ///
    /// # Errors
    /// Returns an error if the read fails.
    pub fn serving(&self, seat: SeatId, requester: SeatId) -> Result<bool, StoreError> {
        self.with_connection(|connection| {
            Ok(connection.query_row(
                "SELECT EXISTS(SELECT 1 FROM tasks WHERE owner=?1 AND requester_seat=?2
                     AND status='working')",
                params![seat.to_string(), requester.to_string()],
                |row| row.get(0),
            )?)
        })
    }

    /// The unanswered requests a project's seats, or one seat, hold. Read before stopping them.
    ///
    /// # Errors
    /// Returns an error if the read fails or a stored ID is malformed.
    pub fn open_requests(
        &self,
        project: Option<ProjectId>,
        seat: Option<SeatId>,
    ) -> Result<Vec<TaskId>, StoreError> {
        self.with_connection(|connection| {
            let mut statement = connection.prepare(
                "SELECT id FROM tasks WHERE project_id IS ?1 AND (?2 IS NULL OR owner=?2)
                     AND status IN ('waiting','working')",
            )?;
            let rows = statement.query_map(
                params![
                    project.map(|id| id.to_string()),
                    seat.map(|id| id.to_string())
                ],
                |row| row.get::<_, String>(0),
            )?;
            rows.map(|row| parse_id(&row?)).collect()
        })
    }

    /// Which of `requests` ended stopped, once a Stop has settled.
    ///
    /// # Errors
    /// Returns an error if the read fails or a stored ID is malformed.
    pub fn stopped_requests(&self, requests: &[TaskId]) -> Result<Vec<StoppedRequest>, StoreError> {
        self.with_connection(|connection| {
            let mut statement = connection.prepare(
                "SELECT t.owner,t.requester_seat,asker.project_id,t.outcome
                 FROM tasks t JOIN seats asker ON asker.id=t.requester_seat
                 WHERE t.status='stopped' AND t.id IN (SELECT value FROM json_each(?1))",
            )?;
            let mut rows = statement.query([serde_json::to_string(requests)?])?;
            let mut stopped = Vec::new();
            while let Some(row) = rows.next()? {
                stopped.push(StoppedRequest {
                    owner: parse_id(&row.get::<_, String>(0)?)?,
                    requester: parse_id(&row.get::<_, String>(1)?)?,
                    requester_project: row
                        .get::<_, Option<String>>(2)?
                        .map(|id| parse_id(&id))
                        .transpose()?,
                    asked: row.get(3)?,
                });
            }
            Ok(stopped)
        })
    }

    /// Whether something will still continue `task`; see [`held!`].
    ///
    /// # Errors
    /// Returns an error if the read fails.
    pub fn work_is_waiting(&self, task: TaskId) -> Result<bool, StoreError> {
        self.with_connection(|connection| is_held(connection, task))
    }
}
