use crate::{CreateWorkInput, TransactionBehavior, work_creation::persist_create_work};
use crate::{Store, StoreError, parse_id, parse_timestamp, seat_view::timestamp_text};
use hull_core::{
    ContentBlock, Message, MessageId, ProjectId, Role, RunId, RunState, SeatId, TaskId, Timestamp,
};
use rusqlite::{OptionalExtension, Transaction, params};
use sha2::{Digest, Sha256};

pub(crate) fn pending_matches_triage_claim(
    transaction: &Transaction<'_>,
    pending: &PendingMessage,
) -> Result<bool, StoreError> {
    let saved: Option<(Option<String>, String)> = transaction.query_row(
        "SELECT away_triage_json,ambiguous_triage_json FROM decisions WHERE (json_extract(away_triage_json, '$.state')='claimed' AND json_extract(away_triage_json, '$.message')=?1) OR EXISTS(SELECT 1 FROM json_each(ambiguous_triage_json) WHERE value=?1) ORDER BY EXISTS(SELECT 1 FROM json_each(ambiguous_triage_json) WHERE value=?1) DESC LIMIT 1",
        [pending.id.to_string()], |row| Ok((row.get(0)?, row.get(1)?)),
    ).optional()?;
    let Some((away, ambiguous)) = saved else {
        return Ok(true);
    };
    let ambiguous: Vec<MessageId> = serde_json::from_str(&ambiguous)?;
    if ambiguous.contains(&pending.id) {
        return Ok(false);
    }
    let away = away.as_deref().map(serde_json::from_str).transpose()?;
    let Some(hull_core::AwayTriage::Claimed {
        message_fingerprint,
        ..
    }) = away
    else {
        return Ok(false);
    };
    let exact = read_hull_pending(transaction, pending.seat, pending.id)?
        .is_some_and(|row| row == *pending)
        && triage_message_fingerprint(pending)? == message_fingerprint;
    let seen: bool = transaction.query_row(
        "SELECT EXISTS(SELECT 1 FROM transcripts WHERE message_id=?1)",
        [pending.id.to_string()],
        |row| row.get(0),
    )?;
    Ok(exact && !seen)
}

/// The turn ends with one answer, which goes to everyone whose message joined it.
const STEERED_NOTE: &str = "\n\n(This arrived during your current turn. Your final answer goes to everyone you owe a result, so cover this and the work you were already doing.)";

/// A message to a seat that has not yet been handed to that seat's turn.
#[derive(Clone, Debug, PartialEq)]
pub struct PendingMessage {
    pub id: MessageId,
    pub seat: SeatId,
    /// The project and task that receive the message; None for the Hull lead, which has neither.
    pub work: Option<(ProjectId, TaskId)>,
    pub from_seat: SeatId,
    pub text: String,
    /// Optional user-facing summary; model-facing text remains unchanged.
    pub display_text: Option<String>,
    pub created_at: Timestamp,
    /// The user's own message with its files, for one typed while its seat was busy. Other rows
    /// are framed again from their sender when delivered.
    pub user_message: Option<Message>,
}

/// What a finished run's answer depends on; see [`Store::run_outcome`].
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RunOutcome {
    pub asked: bool,
    pub reply: Option<String>,
}

/// A request a seat still owes an answer; see [`Store::open_requests`].
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OpenRequest {
    pub task: TaskId,
    pub requester: SeatId,
    pub text: String,
    /// Work passed on after the request arrived has not returned, so its answer is not ready.
    pub handed_off: bool,
}

pub(super) fn insert_pending_in_transaction(
    transaction: &rusqlite::Transaction<'_>,
    message: &PendingMessage,
    task: Option<TaskId>,
) -> Result<(), StoreError> {
    transaction.execute(
        "INSERT INTO pending_messages(id, seat_id, task_id, from_seat, from_name, text, display_text, created_at, message_json) VALUES (?1, ?2, ?3, ?4, (SELECT name FROM seats WHERE id=?4), ?5, ?6, ?7, ?8)",
        params![message.id.to_string(), message.seat.to_string(), task.map(|task| task.to_string()), message.from_seat.to_string(), message.text, message.display_text, timestamp_text(message.created_at), message.user_message.as_ref().map(serde_json::to_string).transpose()?],
    )?;
    Ok(())
}

pub(super) fn triage_message_fingerprint(message: &PendingMessage) -> Result<[u8; 32], StoreError> {
    let bytes = serde_json::to_vec(&(
        message.id,
        message.seat,
        message.work,
        message.from_seat,
        &message.text,
        &message.display_text,
        timestamp_text(message.created_at),
    ))?;
    Ok(Sha256::digest(bytes).into())
}

pub(super) fn read_hull_pending(
    transaction: &rusqlite::Transaction<'_>,
    hull: SeatId,
    id: MessageId,
) -> Result<Option<PendingMessage>, StoreError> {
    let row: Option<(String, Option<String>, String)> = transaction.query_row(
        "SELECT text,display_text,created_at FROM pending_messages WHERE id=?1 AND seat_id=?2 AND from_seat=?2 AND task_id IS NULL",
        params![id.to_string(), hull.to_string()], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
    ).optional()?;
    let Some((text, display_text, created_at)) = row else {
        return Ok(None);
    };
    Ok(Some(PendingMessage {
        id,
        seat: hull,
        work: None,
        from_seat: hull,
        text,
        display_text,
        created_at: parse_timestamp(&created_at)?,
        user_message: None,
    }))
}

pub(super) fn remove_claimed_triage(
    transaction: &rusqlite::Transaction<'_>,
    hull: SeatId,
    id: MessageId,
    expected: [u8; 32],
) -> Result<bool, StoreError> {
    let Some(message) = read_hull_pending(transaction, hull, id)? else {
        return Ok(false);
    };
    if triage_message_fingerprint(&message)? != expected {
        return Ok(false);
    }
    Ok(transaction.execute("DELETE FROM pending_messages WHERE id=?1", [id.to_string()])? == 1)
}

pub(super) fn framed_pending_text(
    transaction: &rusqlite::Transaction<'_>,
    pending: &PendingMessage,
) -> Result<(String, String), StoreError> {
    let (sender, label) = sender_label(
        transaction,
        pending.work.map(|(project, _)| project),
        pending.from_seat,
        Some(pending.id),
    )?;
    Ok((format!("Message from {sender}:\n\n{}", pending.text), label))
}

fn unique_project_seat(
    transaction: &rusqlite::Transaction<'_>,
    project: ProjectId,
    name: &str,
    expected: Option<SeatId>,
) -> Result<Option<SeatId>, StoreError> {
    crate::validate_project_exists(transaction, project)?;
    // SQLite narrows candidates; Rust decides equality, including embedded NUL and non-ASCII.
    let mut statement = transaction
        .prepare("SELECT id,name FROM seats WHERE project_id=?1 AND name=?2 COLLATE NOCASE")?;
    let mut rows = statement.query(params![project.to_string(), name])?;
    let mut matched = None;
    while let Some(row) = rows.next()? {
        let candidate: String = row.get(1)?;
        if candidate.eq_ignore_ascii_case(name) {
            if matched.is_some() {
                matched = None;
                break;
            }
            matched = Some(parse_id(&row.get::<_, String>(0)?)?);
        }
    }
    if expected.is_some() && matched != expected {
        return Err(StoreError::Team(crate::TeamErrorKind::SeatNotFound));
    }
    Ok(matched)
}

/// How the model is told who sent a message, and the `Project / Pod / Seat` path people see.
fn sender_label(
    connection: &rusqlite::Connection,
    recipient_project: Option<ProjectId>,
    from_seat: SeatId,
    pending: Option<MessageId>,
) -> Result<(String, String), StoreError> {
    let is_hull_lead: bool = connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM seats WHERE id=?1 AND project_id IS NULL AND role='lead')",
        [from_seat.to_string()],
        |row| row.get(0),
    )?;
    if is_hull_lead {
        return Ok((
            "Hull (send_message to \"Hull\" to reach it)".to_owned(),
            "Hull".to_owned(),
        ));
    }
    let sender = connection.query_row(
        "SELECT seats.name, projects.id, projects.name, pods.name FROM seats LEFT JOIN projects ON projects.id=seats.project_id LEFT JOIN pods ON pods.id=seats.pod_id WHERE seats.id=?1",
        [from_seat.to_string()],
        |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, Option<String>>(1)?,
                row.get::<_, Option<String>>(2)?,
                row.get::<_, Option<String>>(3)?,
            ))
        },
    ).optional()?;
    Ok(match sender {
        Some((name, Some(project_id), Some(project), pod)) => {
            let path = match pod {
                Some(pod) => format!("{project} / {pod} / {name}"),
                None => format!("{project} / {name}"),
            };
            let escaped_name = crate::seat_view::escape_c0_and_del(&name);
            let escaped_project = crate::seat_view::escape_c0_and_del(&project);
            let changed = escaped_name != name || escaped_project != project;
            let same_project = recipient_project.is_some_and(|id| id.to_string() == project_id);
            let sender = if same_project {
                format!("{escaped_name} (a teammate on this project)")
            } else {
                format!("{escaped_name} on {escaped_project}")
            };
            let sender = if changed || (recipient_project.is_some() && !same_project) {
                format!("{sender} (reply using project_id {project_id} and seat_id {from_seat})")
            } else {
                sender
            };
            (sender, path)
        }
        Some((name, ..)) => (name.clone(), name),
        None => match pending {
            Some(pending) => connection
                .query_row(
                    "SELECT from_name FROM pending_messages WHERE id=?1",
                    [pending.to_string()],
                    |row| row.get::<_, Option<String>>(0),
                )
                .optional()?
                .flatten()
                .map(|name| {
                    let name = crate::seat_view::escape_c0_and_del(&name);
                    (format!("{name} (removed)"), format!("{name} (removed)"))
                })
                .unwrap_or_else(|| (from_seat.to_string(), from_seat.to_string())),
            None => (from_seat.to_string(), from_seat.to_string()),
        },
    })
}

// Stopped assignments no longer hold up their siblings, whether Hull is busy or idle.
fn hull_group_ready(
    connection: &rusqlite::Connection,
    tasks: &[TaskId],
) -> Result<bool, StoreError> {
    Ok(connection.query_row(
        "SELECT NOT EXISTS(
            SELECT 1 FROM tasks t WHERE t.requester_seat=?1 AND t.id IN (SELECT value FROM json_each(?2))
            AND t.reply_message_id IS NULL AND t.state!='cancelled' AND NOT EXISTS(
                SELECT 1 FROM runs r WHERE r.rowid=(SELECT rowid FROM runs WHERE task_id=t.id
                ORDER BY started_at DESC, rowid DESC LIMIT 1) AND r.state IN ('cancelled','interrupted')))",
        params![SeatId::HULL_LEAD.to_string(), serde_json::to_string(tasks)?],
        |row| row.get(0),
    )?)
}

/// Whether a message waiting for Hull can be read now: only an answer in a grouped handoff waits,
/// until the rest of its group has arrived.
fn hull_reply_ready(connection: &rusqlite::Connection, id: MessageId) -> Result<bool, StoreError> {
    let input: Option<String> = connection
        .query_row(
            "SELECT input_json FROM tasks WHERE reply_message_id=?1 AND requester_seat=?2",
            params![id.to_string(), SeatId::HULL_LEAD.to_string()],
            |row| row.get(0),
        )
        .optional()?
        .flatten();
    let input: Vec<Message> = serde_json::from_str(input.as_deref().unwrap_or("[]"))?;
    input
        .first()
        .and_then(Message::reply_group)
        .map_or(Ok(true), |group| hull_group_ready(connection, group))
}

/// A wait belongs to the accepted assignments in one Hull tool turn. Only final replies
/// have a task pointing back to their message. Questions and updates bypass the group.
pub(super) fn hull_reply(
    connection: &rusqlite::Connection,
    id: MessageId,
    original: &Message,
) -> Result<Option<(Message, Vec<String>)>, StoreError> {
    let hull = SeatId::HULL_LEAD.to_string();
    let Some(input): Option<Option<String>> = connection
        .query_row(
            "SELECT t.input_json FROM pending_messages p
         LEFT JOIN tasks t ON t.reply_message_id=p.id AND t.requester_seat=p.seat_id
         WHERE p.id=?1 AND p.seat_id=?2",
            params![id.to_string(), hull],
            |row| row.get(0),
        )
        .optional()?
    else {
        return Ok(None);
    };
    let input: Vec<Message> = serde_json::from_str(input.as_deref().unwrap_or("[]"))?;
    let Some(tasks) = input.first().and_then(Message::reply_group) else {
        return Ok(Some((original.clone(), vec![])));
    };
    if !hull_group_ready(connection, tasks)? {
        return Ok(None);
    }
    let mut statement = connection.prepare(
        "SELECT p.id,p.from_seat,p.text,p.display_text,t.title
         FROM tasks t JOIN pending_messages p ON p.id=t.reply_message_id AND p.seat_id=t.requester_seat
         WHERE t.requester_seat=?1 AND t.id=?2",
    )?;
    let mut ids = Vec::new();
    let mut content = Vec::new();
    let mut display = Vec::new();
    for task in tasks {
        let mut rows = statement.query(params![hull, task.to_string()])?;
        let Some(row) = rows.next()? else { continue };
        let reply: String = row.get(0)?;
        let from: String = row.get(1)?;
        let pending = parse_id(&reply)?;
        let (sender, label) = sender_label(connection, None, parse_id(&from)?, Some(pending))?;
        let text: String = row.get(2)?;
        let summary = row
            .get::<_, Option<String>>(3)?
            .unwrap_or_else(|| text.clone());
        let title: String = row.get(4)?;
        content.push(format!(
            "Final reply from {sender} for {title:?}:\n\n{text}"
        ));
        display.push(format!("{label}: {summary}"));
        if reply != id.to_string() {
            ids.push(reply);
        }
    }
    if ids.is_empty() {
        return Ok(Some((original.clone(), ids)));
    }
    // Some providers send each text block as a separate user turn.
    let text = content.join("\n\n");
    Ok(Some((
        Message::new(id, Role::User, vec![ContentBlock::Text { text }])
            .with_sender_label("Team".into())
            .with_display_text(display.join("\n\n")),
        ids,
    )))
}

fn hull_assignment_input(
    connection: &rusqlite::Connection,
    task: TaskId,
) -> Result<Vec<Message>, StoreError> {
    let json: Option<String> = connection
        .query_row(
            "SELECT input_json FROM tasks WHERE id=?1 AND requester_seat=?2",
            params![task.to_string(), SeatId::HULL_LEAD.to_string()],
            |row| row.get(0),
        )
        .optional()?;
    Ok(serde_json::from_str(json.as_deref().unwrap_or("[]"))?)
}

/// The unanswered requests behind `run`, each with its row ID, before checking passed-on work.
fn owed_requests(
    connection: &rusqlite::Connection,
    run: &str,
    owner: SeatId,
) -> Result<Vec<(i64, OpenRequest)>, StoreError> {
    let mut statement = connection.prepare(
        // A turn leads to the others on its task, and through each result it read to the turn that
        // passed that work on. A failed turn read only its own task: whatever joined it is
        // delivered again.
        "WITH RECURSIVE mine(run,task,done) AS MATERIALIZED (
            SELECT id,task_id,state IN ('running','completed') FROM runs
            WHERE seat_id=?2 AND (id=?1 OR state IN ('running','completed'))),
         came_back(reader,sender) AS MATERIALIZED (
            SELECT mine.run,sent.requester_run FROM tasks sent
            JOIN transcripts ON transcripts.message_id=sent.reply_message_id
            JOIN mine ON mine.run=transcripts.run_id
            WHERE sent.requester_seat=?2 AND (mine.done OR sent.reply_message_id=(
                SELECT json_extract(input_json,'$[0].id') FROM tasks WHERE id=mine.task))),
         turns(run,task,done) AS (
            SELECT run,task,done FROM mine WHERE run=?1
            UNION SELECT mine.run,mine.task,mine.done FROM turns JOIN mine ON mine.task=turns.task
            UNION SELECT mine.run,mine.task,mine.done FROM turns
                JOIN came_back ON came_back.reader=turns.run JOIN mine ON mine.run=came_back.sender),
         served(id) AS (
            SELECT CASE WHEN origin.owner=?2 THEN origin.id ELSE task.id END
            FROM tasks task LEFT JOIN tasks origin ON origin.id=task.origin_task
            WHERE task.owner=?2 AND (task.id IN (SELECT task FROM turns)
                OR EXISTS(SELECT 1 FROM transcripts
                    WHERE message_id=json_extract(task.input_json,'$[0].id')
                        AND run_id IN (SELECT run FROM turns WHERE done))))
         SELECT rowid,id,requester_seat,outcome FROM tasks
         WHERE id IN (SELECT id FROM served) AND requester_seat<>?2 AND state<>'cancelled'
            AND reply_message_id IS NULL AND outcome IS NOT NULL
         ORDER BY rowid",
    )?;
    let rows = statement.query_map(params![run, owner.to_string()], |row| {
        Ok((
            row.get::<_, i64>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
            row.get::<_, String>(3)?,
        ))
    })?;
    rows.map(|row| {
        let (made, task, requester, text) = row?;
        Ok((
            made,
            OpenRequest {
                task: parse_id(&task)?,
                requester: parse_id(&requester)?,
                text,
                handed_off: false,
            },
        ))
    })
    .collect()
}

impl Store {
    /// Claims a user message steered into its seat's running turn.
    ///
    /// The queued row is consumed in the same transaction as the transcript insertion. A caller
    /// can safely retry the UI action after a rejected claim.
    pub fn claim_queued_user_message(
        &self,
        run: RunId,
        message: &Message,
    ) -> Result<Message, StoreError> {
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let record = crate::runs::load_run(&transaction, run)?;
            let saved: Option<String> = transaction
                .query_row(
                    "DELETE FROM pending_messages WHERE id=?1 AND seat_id=?2
                     AND claimed_run IS NULL AND message_json IS NOT NULL RETURNING message_json",
                    params![message.id().to_string(), record.context.owner.to_string()],
                    |row| row.get(0),
                )
                .optional()?;
            let saved: Option<Message> = saved.as_deref().map(serde_json::from_str).transpose()?;
            if record.state != RunState::Running || saved.as_ref() != Some(message) {
                return Err(StoreError::Run(crate::RunErrorKind::InvalidTransition));
            }
            crate::transcript::insert_transcript(
                &transaction,
                &record.context,
                record.attempt,
                message,
            )?;
            transaction.commit()?;
            Ok(message.clone())
        })
    }

    /// Attaches every message from another seat that is waiting for this running seat, including
    /// requests and final answers. Hull reads the answers of one grouped handoff together.
    ///
    /// # Errors
    /// Rolls back the whole batch if the attempt changed or a transcript write failed.
    pub fn claim_waiting_messages(
        &self,
        run: RunId,
        attempt: crate::AttemptId,
    ) -> Result<Vec<Message>, StoreError> {
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let record = crate::runs::load_run(&transaction, run)?;
            let context = record.context;
            if record.state != hull_core::RunState::Running || record.attempt != attempt {
                return Err(StoreError::Run(crate::RunErrorKind::InvalidTransition));
            }
            let pending = Self::read_pending(&transaction, context.project(), Some(context.owner))?;
            let mut claimed = Vec::with_capacity(pending.len());
            for row in pending {
                if context.project().is_none() && !hull_reply_ready(&transaction, row.id)? {
                    continue;
                }
                let (mut text, sender) = framed_pending_text(&transaction, &row)?;
                let mut display = row.display_text;
                if let Some((_, task)) = row.work {
                    // The saved input may also carry a new seat's first brief.
                    let input: Option<String> = transaction.query_row(
                        "SELECT input_json FROM tasks WHERE id=?1",
                        [task.to_string()],
                        |row| row.get(0),
                    )?;
                    let input: Vec<Message> =
                        serde_json::from_str(input.as_deref().unwrap_or("[]"))?;
                    if let [saved] = input.as_slice()
                        && let [ContentBlock::Text { text: saved }] = saved.content()
                    {
                        text.clone_from(saved);
                    }
                    display.get_or_insert_with(|| text.clone());
                    text.push_str(STEERED_NOTE);
                }
                let mut message =
                    Message::new(row.id, Role::User, vec![ContentBlock::Text { text }])
                        .with_sender_label(sender);
                if let Some(display) = display {
                    message = message.with_display_text(display);
                }
                transaction.execute(
                    "UPDATE pending_messages SET claimed_run=?1 WHERE id=?2",
                    params![run.to_string(), row.id.to_string()],
                )?;
                crate::transcript::insert_transcript(&transaction, &context, attempt, &message)?;
                claimed.push(message);
            }
            transaction.commit()?;
            Ok(claimed)
        })
    }

    /// Remember the tasks in a single handoff on their saved assignment inputs, outside provider content.
    ///
    /// # Errors
    /// Fails if the run no longer owns Hull or the assignments cannot be saved.
    pub fn group_hull_assignments(
        &self,
        run: RunId,
        assignments: &[(TaskId, Option<TaskId>)],
    ) -> Result<(), StoreError> {
        self.with_connection(|connection| {
            let tx = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            crate::runs::validate_live_message_sender(&tx, run, SeatId::HULL_LEAD)?;
            let mut tasks = Vec::new();
            for (_, continued) in assignments {
                let Some(continued) = continued else { continue };
                let input = hull_assignment_input(&tx, *continued)?;
                if let Some(group) = input.first().and_then(Message::reply_group) {
                    for task in group {
                        if !tasks.contains(task) {
                            tasks.push(*task);
                        }
                    }
                } else if !tasks.contains(continued) {
                    tasks.push(*continued);
                }
            }
            for (task, _) in assignments {
                if !tasks.contains(task) {
                    tasks.push(*task);
                }
            }
            if tasks.len() < 2 {
                tx.commit()?;
                return Ok(());
            }
            for task in &tasks {
                let mut input = hull_assignment_input(&tx, *task)?;
                let first = input.first_mut().ok_or(StoreError::Work(
                    crate::WorkErrorKind::InvalidExecutionInput,
                ))?;
                first.set_reply_group(&tasks);
                tx.execute(
                    "UPDATE tasks SET input_json=?2 WHERE id=?1",
                    params![
                        task.to_string(),
                        crate::work_creation::task_input_json(&input)?
                    ],
                )?;
            }
            tx.commit()?;
            Ok(())
        })
    }

    /// Whether a Hull assignment can be extended by a later related handoff.
    ///
    /// # Errors
    /// Returns an error if the assignment state cannot be read.
    pub fn waiting_hull_assignment(&self, task: TaskId) -> Result<bool, StoreError> {
        self.with_connection(|connection| {
            connection.query_row(
                "SELECT EXISTS(
                    SELECT 1 FROM tasks t WHERE t.id=?1 AND t.requester_seat=?2 AND (
                        EXISTS(SELECT 1 FROM pending_messages WHERE id=t.reply_message_id AND claimed_run IS NULL)
                        OR (t.state='pending' AND t.reply_message_id IS NULL AND NOT EXISTS(
                            SELECT 1 FROM runs r WHERE r.rowid=(
                                SELECT rowid FROM runs WHERE task_id=t.id ORDER BY started_at DESC, rowid DESC LIMIT 1
                            ) AND r.state IN ('failed','interrupted','cancelled')
                        ))
                    )
                )",
                params![task.to_string(), SeatId::HULL_LEAD.to_string()],
                |row| row.get(0),
            ).map_err(StoreError::from)
        })
    }

    /// An earlier reply may be waiting on a seat that has just stopped.
    ///
    /// # Errors
    /// Returns an error if the assignment or its pending replies cannot be read.
    pub fn waiting_hull_reply(
        &self,
        project: ProjectId,
        task: TaskId,
    ) -> Result<Option<PendingMessage>, StoreError> {
        let (_, input) = self.task_input_and_scope(project, task)?;
        let Some(group) = input
            .as_deref()
            .and_then(|messages| messages.first())
            .and_then(Message::reply_group)
        else {
            return Ok(None);
        };
        let id: Option<MessageId> = self.with_connection(|connection| {
            let mut query = connection.prepare(
                "SELECT p.id FROM tasks t JOIN pending_messages p ON p.id=t.reply_message_id
                WHERE t.id=?1 AND t.requester_seat=?2 AND p.seat_id=t.requester_seat",
            )?;
            for member in group {
                let id: Option<String> = query
                    .query_row(
                        params![member.to_string(), SeatId::HULL_LEAD.to_string()],
                        |row| row.get(0),
                    )
                    .optional()?;
                if let Some(id) = id {
                    return Ok(Some(parse_id(&id)?));
                }
            }
            Ok(None)
        })?;
        let Some(id) = id else { return Ok(None) };
        Ok(self
            .pending_messages(None)?
            .into_iter()
            .find(|pending| pending.id == id))
    }

    /// Prepares one complete reply. Earlier arrivals stay pending until the last answer.
    ///
    /// # Errors
    /// Fails if the message was withdrawn or the store cannot read the replies.
    pub fn pending_hull_reply(&self, message: &Message) -> Result<Option<Message>, StoreError> {
        self.with_connection(|connection| {
            Ok(hull_reply(connection, message.id(), message)?.map(|(reply, _)| reply))
        })
    }

    /// Resolves a unique seat name within one project using ASCII-insensitive comparison.
    ///
    /// # Errors
    /// Returns an error if the project or its seats cannot be read.
    pub fn unique_project_seat(
        &self,
        project: ProjectId,
        name: &str,
    ) -> Result<Option<SeatId>, StoreError> {
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
            let result = unique_project_seat(&transaction, project, name, None)?;
            transaction.commit()?;
            Ok(result)
        })
    }

    /// Returns the sender identity used in messages and their pinned execution inputs.
    ///
    /// # Errors
    /// Returns an error if the sender cannot be read.
    pub fn message_sender_label(
        &self,
        recipient_project: Option<ProjectId>,
        from_seat: SeatId,
    ) -> Result<(String, String), StoreError> {
        self.with_connection(|connection| {
            sender_label(connection, recipient_project, from_seat, None)
        })
    }

    /// Read the stored text, including any progress attached when the reply was saved.
    ///
    /// # Errors
    /// Returns an error if the message or sender cannot be read.
    pub fn pending_hull_message(
        &self,
        message: MessageId,
        from_seat: SeatId,
    ) -> Result<(String, String), StoreError> {
        self.with_connection(|connection| {
            let (sender, label) = sender_label(connection, None, from_seat, Some(message))?;
            let text: String = connection.query_row(
                "SELECT text FROM pending_messages WHERE id=?1 AND from_seat=?2 AND seat_id=?3",
                params![
                    message.to_string(),
                    from_seat.to_string(),
                    SeatId::HULL_LEAD.to_string()
                ],
                |row| row.get(0),
            )?;
            Ok((format!("Message from {sender}:\n\n{text}"), label))
        })
    }

    /// Records a message and, for a project seat, the task that will receive it in one transaction,
    /// with the request that task serves (see [`Store::open_requests`]).
    ///
    /// # Errors
    /// Returns an error if the seat does not exist or the write fails.
    pub fn insert_pending_message(
        &self,
        message: &PendingMessage,
        work: Option<(&CreateWorkInput, Option<TaskId>)>,
    ) -> Result<(), StoreError> {
        self.insert_pending_message_inner(message, work, None, None, None)
            .map(|_| ())
    }

    /// Records a message only while its sender's run still owns its project.
    /// When named, revalidates the recipient's unique project name in the same transaction.
    ///
    /// # Errors
    /// Returns an error if the run, sender or target is invalid, or persistence fails.
    pub fn insert_pending_message_for_run(
        &self,
        message: &PendingMessage,
        work: Option<(&CreateWorkInput, Option<TaskId>)>,
        authority: (RunId, Option<&str>),
    ) -> Result<(), StoreError> {
        self.insert_pending_message_inner(message, work, Some(authority), None, None)
            .map(|_| ())
    }

    /// Records the sole automatic reply which settles `request`, together with its delivery.
    /// Returns false when another completed branch already settled that request.
    pub fn insert_final_reply_message(
        &self,
        message: &PendingMessage,
        work: Option<(&CreateWorkInput, Option<TaskId>)>,
        request: TaskId,
    ) -> Result<bool, StoreError> {
        self.insert_pending_message_inner(message, work, None, Some(request), None)
    }

    /// Records an explicit final reply while its sender’s run still owns its project.
    /// Returns false when another completed branch already settled that request.
    pub fn insert_final_reply_message_for_run(
        &self,
        message: &PendingMessage,
        work: Option<(&CreateWorkInput, Option<TaskId>)>,
        authority: (RunId, Option<&str>),
        request: TaskId,
    ) -> Result<bool, StoreError> {
        self.insert_pending_message_inner(message, work, Some(authority), Some(request), None)
    }

    /// Retains a status update for Hull until the final reply to the same request arrives.
    ///
    /// # Errors
    /// Returns an error if the sender no longer owns its run or request.
    pub fn insert_deferred_hull_progress_for_run(
        &self,
        message: &PendingMessage,
        authority: (RunId, Option<&str>),
        request: TaskId,
    ) -> Result<(), StoreError> {
        self.insert_pending_message_inner(message, None, Some(authority), None, Some(request))
            .map(|_| ())
    }

    fn insert_pending_message_inner(
        &self,
        message: &PendingMessage,
        work: Option<(&CreateWorkInput, Option<TaskId>)>,
        authority: Option<(RunId, Option<&str>)>,
        settles_request: Option<TaskId>,
        deferred_progress_for: Option<TaskId>,
    ) -> Result<bool, StoreError> {
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some((run, expected_name)) = authority {
                crate::runs::validate_live_message_sender(&transaction, run, message.from_seat)?;
                if let Some((project, _)) = message.work {
                    crate::work_validation::validate_seat_membership(
                        &transaction,
                        project,
                        message.seat,
                    )?;
                    crate::work_validation::validate_active_project(&transaction, project)?;
                    expected_name.map_or(Ok(()), |name| {
                        unique_project_seat(&transaction, project, name, Some(message.seat))
                            .map(|_| ())
                    })?;
                } else {
                    if expected_name.is_some() {
                        return Err(StoreError::Team(crate::TeamErrorKind::SeatNotFound));
                    }
                    crate::seat_view::validate_seat_scope(&transaction, None, message.seat)?;
                }
            }
            let mut message = std::borrow::Cow::Borrowed(message);
            if let Some(request) = settles_request {
                let settled = transaction.execute(
                    "UPDATE tasks SET reply_message_id=?2 WHERE id=?1 AND reply_message_id IS NULL",
                    params![request.to_string(), message.id.to_string()],
                )?;
                if settled == 0 {
                    transaction.commit()?;
                    return Ok(false);
                }
                if message.seat == SeatId::HULL_LEAD {
                    let mut statement = transaction.prepare(
                        "SELECT text FROM pending_messages WHERE seat_id=?1 AND task_id=?2 ORDER BY created_at, rowid",
                    )?;
                    let updates = statement
                        .query_map(params![SeatId::HULL_LEAD.to_string(), request.to_string()], |row| {
                            row.get::<_, String>(0)
                        })?
                        .collect::<Result<Vec<_>, _>>()?;
                    if !updates.is_empty() {
                        message.to_mut().text = format!(
                            "Progress updates before the final result:\n\n{}\n\nFinal result:\n\n{}",
                            updates.join("\n\n"),
                            message.text
                        );
                        transaction.execute(
                            "DELETE FROM pending_messages WHERE seat_id=?1 AND task_id=?2",
                            params![SeatId::HULL_LEAD.to_string(), request.to_string()],
                        )?;
                    }
                    if let Some((run, _)) = authority {
                        // Keep delivery evidence in the model input and out of the chat preview.
                        let reply = message.to_mut();
                        reply.display_text.get_or_insert_with(|| reply.text.clone());
                        reply.text = format!("Explicit send_message final=true from run_id {run}\n\n{}", reply.text);
                    }
                }
            }
            if let Some(request) = deferred_progress_for {
                if message.seat != SeatId::HULL_LEAD || message.work.is_some() {
                    return Err(StoreError::Work(crate::WorkErrorKind::InvalidExecutionInput));
                }
                let open: bool = transaction.query_row(
                    "SELECT EXISTS(SELECT 1 FROM tasks WHERE id=?1 AND owner=?2 AND requester_seat=?3 AND reply_message_id IS NULL)",
                    params![request.to_string(), message.from_seat.to_string(), SeatId::HULL_LEAD.to_string()],
                    |row| row.get(0),
                )?;
                if !open {
                    return Err(StoreError::Work(crate::WorkErrorKind::InvalidExecutionInput));
                }
            }
            if let Some((work, origin)) = work {
                if message.work != Some((work.scope.project(), work.task))
                    || message.seat != work.owner
                {
                    return Err(StoreError::Work(
                        crate::WorkErrorKind::InvalidExecutionInput,
                    ));
                }
                // The task starts from exactly this message, framed with its sender as it is now.
                let (text, sender) = framed_pending_text(&transaction, &message)?;
                let mut framed =
                    Message::new(message.id, Role::User, vec![ContentBlock::Text { text }]);
                if let Some(display) = &message.display_text {
                    framed = framed.with_display_text(display.clone());
                }
                if work.input != [framed.with_sender_label(sender)] {
                    return Err(StoreError::Work(
                        crate::WorkErrorKind::InvalidExecutionInput,
                    ));
                }
                persist_create_work(&transaction, work)?;
                // A reply is born settled: it answers a request, so nothing is owed back for it.
                transaction.execute(
                    "UPDATE tasks SET requester_seat=?2,requester_run=?3,origin_task=?4,reply_message_id=?5 WHERE id=?1",
                    params![
                        work.task.to_string(),
                        message.from_seat.to_string(),
                        authority.map(|(run, _)| run.to_string()),
                        origin.map(|task| task.to_string()),
                        settles_request.map(|_| message.id.to_string())
                    ],
                )?;
            }
            insert_pending_in_transaction(
                &transaction,
                &message,
                deferred_progress_for.or_else(|| message.work.map(|(_, task)| task)),
            )?;
            transaction.commit()?;
            Ok(true)
        })
    }

    /// Reads a seat's name and its project's name (None for the Hull lead), which label the
    /// sender of a message.
    ///
    /// # Errors
    /// Returns an error if the read fails.
    pub fn seat_label(&self, seat: SeatId) -> Result<Option<(String, Option<String>)>, StoreError> {
        self.with_connection(|connection| {
            Ok(connection
                .query_row(
                    "SELECT seats.name, projects.name FROM seats LEFT JOIN projects ON projects.id = seats.project_id WHERE seats.id = ?1",
                    [seat.to_string()],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?)
        })
    }

    /// Reads the project a seat belongs to; None when the seat is gone or is the Hull lead.
    ///
    /// # Errors
    /// Returns an error if the read fails or the stored ID is malformed.
    pub fn seat_project(&self, seat: SeatId) -> Result<Option<ProjectId>, StoreError> {
        self.with_connection(|connection| {
            let project: Option<Option<String>> = connection
                .query_row(
                    "SELECT project_id FROM seats WHERE id = ?1",
                    [seat.to_string()],
                    |row| row.get(0),
                )
                .optional()?;
            project.flatten().as_deref().map(parse_id).transpose()
        })
    }

    /// Drops undelivered messages to a project's seats, or to one seat when `seat` is given, and
    /// cancels the tasks created to receive them, along with the still-pending `stopped_tasks` of
    /// runs the caller cancelled. Pending wakes for those seats stop the way a cancelled wake
    /// dispatch does. Nothing here starts again, even after a relaunch.
    /// Returns how many messages and wakes were stopped.
    ///
    /// # Errors
    /// Returns an error if the write fails.
    pub fn stop_pending_seat_work(
        &self,
        project: ProjectId,
        seat: Option<SeatId>,
        stopped_tasks: &[TaskId],
    ) -> Result<usize, StoreError> {
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            for task in stopped_tasks {
                transaction.execute(
                    "UPDATE tasks SET state='cancelled', revision=revision+1 WHERE id=?1 AND project_id=?2 AND state='pending'",
                    params![task.to_string(), project.to_string()],
                )?;
            }
            let seats = "SELECT id FROM seats WHERE project_id=?1 AND (?2 IS NULL OR id=?2)";
            let arguments = params![project.to_string(), seat.map(|seat| seat.to_string())];
            transaction.execute(
                &format!("UPDATE tasks SET state='cancelled', revision=revision+1 WHERE state='pending' AND id IN (SELECT task_id FROM pending_messages WHERE seat_id IN ({seats}))"),
                arguments,
            )?;
            let messages = transaction.execute(
                &format!("DELETE FROM pending_messages WHERE seat_id IN ({seats})"),
                arguments,
            )?;
            let wakes = transaction.execute(
                &format!("UPDATE wake_intents SET last_failure='cancelled', stop_reason='attempts_exhausted', revision=revision+1 WHERE project_id=?1 AND state='pending' AND stop_reason IS NULL AND target_seat IN ({seats})"),
                arguments,
            )?;
            transaction.commit()?;
            Ok(messages + wakes)
        })
    }

    /// The requests `owner` owes an answer to when `run` finishes, oldest first: the one its task
    /// serves, those that joined it, and those of the turns whose passed-on work came back to it.
    ///
    /// A request waits only for work passed on after it was made. Every wait therefore points at a
    /// newer request, so two seats can never wait for each other.
    ///
    /// # Errors
    /// Returns an error if the read fails or a stored ID is malformed.
    pub fn open_requests(&self, run: RunId, owner: SeatId) -> Result<Vec<OpenRequest>, StoreError> {
        self.with_connection(|connection| {
            let owed = owed_requests(connection, &run.to_string(), owner)?;
            let Some((oldest, _)) = owed.first() else {
                return Ok(Vec::new());
            };
            let mut statement = connection.prepare(
                "SELECT sent.requester_run,sent.owner,MAX(sent.rowid) FROM tasks sent
                 WHERE sent.requester_seat=?1 AND sent.rowid>?2 AND sent.requester_run IS NOT NULL
                    AND sent.state<>'cancelled'
                    -- An answer this seat gave is a task for its reader, not work passed on.
                    AND sent.reply_message_id IS NOT json_extract(sent.input_json,'$[0].id')
                    AND (sent.reply_message_id IS NULL OR EXISTS(SELECT 1 FROM pending_messages
                        WHERE id=sent.reply_message_id AND claimed_run IS NOT ?3))
                 GROUP BY sent.requester_run,sent.owner",
            )?;
            let passed_on = statement
                .query_map(params![owner.to_string(), oldest, run.to_string()], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, i64>(2)?,
                    ))
                })?
                .collect::<Result<Vec<_>, _>>()?;
            let mut owed = owed;
            for (sender, worker, sent) in passed_on {
                // The same read that answers these requests when the work comes back.
                let waiting = owed_requests(connection, &sender, owner)?;
                for (made, request) in &mut owed {
                    // A question back to the requester is not work passed on.
                    request.handed_off |= *made < sent
                        && request.requester.to_string() != worker
                        && waiting.iter().any(|(id, _)| id == made);
                }
            }
            Ok(owed.into_iter().map(|(_, request)| request).collect())
        })
    }

    /// The request `task` was made for, which its answer continues.
    ///
    /// # Errors
    /// Returns an error if the read fails or a stored ID is malformed.
    pub fn request_origin(&self, task: TaskId) -> Result<Option<TaskId>, StoreError> {
        self.with_connection(|connection| {
            let origin: Option<String> = connection.query_row(
                "SELECT origin_task FROM tasks WHERE id=?1",
                [task.to_string()],
                |row| row.get(0),
            )?;
            origin.as_deref().map(parse_id).transpose()
        })
    }

    /// Whether `task` only delivered a reply to `owner` and no request is waiting on what `owner`
    /// does with it, so a turn that has nothing to add finishes it.
    ///
    /// # Errors
    /// Returns an error if the read fails or a stored ID is malformed.
    pub fn reply_needs_no_answer(
        &self,
        run: RunId,
        task: TaskId,
        owner: SeatId,
    ) -> Result<bool, StoreError> {
        if !self.open_requests(run, owner)?.is_empty() {
            return Ok(false);
        }
        self.with_connection(|connection| {
            Ok(connection.query_row(
                "SELECT EXISTS(SELECT 1 FROM tasks WHERE id=?1 AND owner=?2
                     AND requester_seat IS NOT NULL AND reply_message_id IS NOT NULL)",
                params![task.to_string(), owner.to_string()],
                |row| row.get(0),
            )?)
        })
    }

    /// What `run`'s answer depends on, read without its transcript: whether it asked the user a
    /// question, and its final reply, or else the result it declared for `task`.
    ///
    /// # Errors
    /// Returns an error if the read fails.
    pub fn run_outcome(&self, run: RunId, task: TaskId) -> Result<RunOutcome, StoreError> {
        self.with_connection(|connection| {
            Ok(connection.query_row(
                "SELECT EXISTS(SELECT 1 FROM decisions WHERE source_run_id=?1),
                    COALESCE((SELECT text FROM run_final_replies WHERE run_id=?1),
                        (SELECT outcome_result FROM tasks WHERE id=?2))",
                params![run.to_string(), task.to_string()],
                |row| {
                    Ok(RunOutcome {
                        asked: row.get(0)?,
                        reply: row.get(1)?,
                    })
                },
            )?)
        })
    }

    /// Deletes a saved message the user took back before its seat read it.
    ///
    /// # Errors
    /// Returns an error if the write fails.
    pub fn delete_pending_message(&self, id: MessageId) -> Result<(), StoreError> {
        self.with_connection(|connection| {
            connection.execute("DELETE FROM pending_messages WHERE id=?1", [id.to_string()])?;
            Ok(())
        })
    }

    /// Whether a saved delivery still has not been attached to another running turn.
    pub fn pending_message_is_unclaimed(&self, id: MessageId) -> Result<bool, StoreError> {
        self.with_connection(|connection| {
            connection
                .query_row(
                    "SELECT claimed_run IS NULL FROM pending_messages WHERE id=?1",
                    [id.to_string()],
                    |row| row.get(0),
                )
                .optional()
                .map(|available: Option<bool>| available.unwrap_or(false))
                .map_err(Into::into)
        })
    }

    /// Finished runs that may still owe an answer, newest first, as the run, its project and task,
    /// and the seat that owes it: the latest run on each open request, and each seat's latest run
    /// when it has any, because a request that joined a turn has none of its own. Finishing
    /// a run and saving its answer are separate writes, so a restart between them leaves one here.
    ///
    /// # Errors
    /// Returns an error if the read fails or a stored ID is malformed.
    pub fn unanswered_requests(
        &self,
    ) -> Result<Vec<(RunId, ProjectId, TaskId, SeatId)>, StoreError> {
        self.with_connection(|connection| {
            let mut statement = connection.prepare(
                "SELECT run.id,run.project_id,run.task_id,run.seat_id
                 FROM runs run JOIN tasks task ON task.id=run.task_id
                 WHERE run.state IN ('completed','failed') AND run.rewound=0
                     AND EXISTS(SELECT 1 FROM tasks request WHERE request.owner=run.seat_id
                         AND request.requester_seat<>run.seat_id
                         AND request.reply_message_id IS NULL AND request.outcome IS NOT NULL
                         AND (request.id IN (task.id,task.origin_task)
                             AND run.rowid=(SELECT latest.rowid FROM runs latest WHERE latest.task_id=run.task_id
                                 AND latest.seat_id=run.seat_id ORDER BY latest.started_at DESC, latest.rowid DESC LIMIT 1)
                             OR run.rowid=(SELECT latest.rowid FROM runs latest
                                 WHERE latest.seat_id=run.seat_id ORDER BY latest.started_at DESC, latest.rowid DESC LIMIT 1)))
                 ORDER BY run.started_at DESC,run.rowid DESC",
            )?;
            let rows = statement.query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?, row.get::<_, String>(2)?, row.get::<_, String>(3)?))
            })?;
            rows.map(|row| {
                let (run, project, task, seat) = row?;
                Ok((parse_id(&run)?, parse_id(&project)?, parse_id(&task)?, parse_id(&seat)?))
            })
            .collect()
        })
    }

    /// Lists projects that have messages waiting for delivery.
    ///
    /// # Errors
    /// Returns an error if the read fails or a row is malformed.
    pub fn projects_with_pending_messages(&self) -> Result<Vec<ProjectId>, StoreError> {
        self.with_connection(|connection| {
            let mut statement = connection.prepare(
                "SELECT DISTINCT seats.project_id FROM pending_messages JOIN seats ON seats.id = pending_messages.seat_id WHERE seats.project_id IS NOT NULL",
            )?;
            let rows = statement.query_map([], |row| row.get::<_, String>(0))?;
            rows.map(|row| parse_id(&row?)).collect()
        })
    }

    /// Lists undelivered messages for a project's seats, or for the Hull lead when `project` is
    /// None, oldest first.
    ///
    /// # Errors
    /// Returns an error if the read fails or a row is malformed.
    pub fn pending_messages(
        &self,
        project: Option<ProjectId>,
    ) -> Result<Vec<PendingMessage>, StoreError> {
        self.with_connection(|connection| Self::read_pending(connection, project, None))
    }

    fn read_pending(
        connection: &rusqlite::Connection,
        project: Option<ProjectId>,
        waiting_for: Option<SeatId>,
    ) -> Result<Vec<PendingMessage>, StoreError> {
        let mut statement = connection.prepare(
                "SELECT pending_messages.id, pending_messages.seat_id, pending_messages.task_id, pending_messages.from_seat, pending_messages.text, pending_messages.display_text, pending_messages.created_at, pending_messages.message_json
                 FROM pending_messages JOIN seats ON seats.id = pending_messages.seat_id
                 WHERE seats.project_id IS ?1 AND claimed_run IS NULL
                 AND NOT (seats.project_id IS NULL AND pending_messages.task_id IS NOT NULL)
                 -- A seat's own wakes and Hull's triage keep their own turn and its checks.
                 AND (?2 IS NULL OR (pending_messages.seat_id=?2 AND message_json IS NULL
                    AND pending_messages.from_seat<>?2))
                 ORDER BY pending_messages.created_at, pending_messages.rowid",
            )?;
        let rows = statement.query_map(
            params![
                project.map(|id| id.to_string()),
                waiting_for.map(|seat| seat.to_string()),
            ],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, Option<String>>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, String>(4)?,
                    row.get::<_, Option<String>>(5)?,
                    row.get::<_, String>(6)?,
                    row.get::<_, Option<String>>(7)?,
                ))
            },
        )?;
        let mut messages = Vec::new();
        for row in rows {
            let (id, seat, task, from_seat, text, display_text, created_at, message) = row?;
            messages.push(PendingMessage {
                id: parse_id(&id)?,
                seat: parse_id(&seat)?,
                work: project.zip(task.as_deref().map(parse_id).transpose()?),
                from_seat: parse_id(&from_seat)?,
                text,
                display_text,
                created_at: parse_timestamp(&created_at)?,
                user_message: message.as_deref().map(serde_json::from_str).transpose()?,
            });
        }
        Ok(messages)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::NewRun;
    use hull_core::{RunTarget, TaskId};

    use tempfile::TempDir;

    fn open_store() -> (TempDir, Store) {
        let directory = TempDir::new().unwrap();
        let store = Store::open(directory.path().join("store.sqlite")).unwrap();
        (directory, store)
    }

    #[test]
    fn hull_reads_waiting_answers_once_and_a_grouped_handoff_only_when_complete() {
        let (_directory, store) = open_store();
        let project = ProjectId::new();
        let sender = SeatId::new();
        store
            .create_project(project, "Project", std::path::Path::new("/project"))
            .unwrap();
        store.create_seat(project, sender, "Seat", "role").unwrap();
        let seat = SeatId::HULL_LEAD;
        let run = RunId::new();
        store
            .begin_run(&NewRun {
                id: run,
                target: RunTarget::Host,
                seat,
                route_id: "route".into(),
                model: "model".into(),
            })
            .unwrap();
        let tasks = [TaskId::new(), TaskId::new(), TaskId::new(), TaskId::new()];
        let replies = tasks.map(|task| {
            let mut input = Message::from_text(Role::User, "check");
            if tasks[2..].contains(&task) {
                input.set_reply_group(&tasks[2..]);
            }
            store
                .create_task_with_input(crate::CreateTaskWithInput {
                    project,
                    task,
                    title: "Task".into(),
                    owner: sender,
                    input: vec![input],
                })
                .unwrap();
            let reply = PendingMessage {
                id: MessageId::new(),
                seat,
                work: None,
                from_seat: sender,
                text: "result".into(),
                display_text: None,
                created_at: Timestamp::now(),
                user_message: None,
            };
            store
                .with_connection(|connection| {
                    connection.execute(
                        "UPDATE tasks SET requester_seat=?1 WHERE id=?2",
                        params![seat.to_string(), task.to_string()],
                    )?;
                    Ok(())
                })
                .unwrap();
            reply
        });
        for i in [0, 1, 3] {
            assert!(
                store
                    .insert_final_reply_message(&replies[i], None, tasks[i])
                    .unwrap()
            );
        }
        let claim = || {
            store
                .claim_waiting_messages(run, crate::AttemptId::FIRST)
                .unwrap()
        };
        assert_eq!(
            claim().iter().map(Message::id).collect::<Vec<_>>(),
            [replies[0].id, replies[1].id]
        );
        assert!(claim().is_empty());
        assert!(
            store
                .insert_final_reply_message(&replies[2], None, tasks[2])
                .unwrap()
        );
        let received = claim();
        assert_eq!(
            received.iter().map(Message::id).collect::<Vec<_>>(),
            [replies[2].id, replies[3].id]
        );
        assert!(claim().is_empty());
        assert!(store.pending_messages(None).unwrap().is_empty());
        store
            .finish_run(run, hull_core::RunState::Cancelled, seat, None)
            .unwrap();
        assert_eq!(store.pending_messages(None).unwrap(), replies);
    }

    /// One turn owes a teammate and Hull, passes work on, and is then asked a question by the worker.
    /// The result comes back during a chat with the user, and still answers both requests.
    #[test]
    fn passed_on_work_holds_only_earlier_requests_and_answers_them_wherever_it_returns() {
        let (_directory, store) = open_store();
        let project = ProjectId::new();
        let [lead, teammate, worker] = [SeatId::new(), SeatId::new(), SeatId::new()];
        store
            .create_project(project, "Project", std::path::Path::new("/project"))
            .unwrap();
        for (seat, name) in [(lead, "Lead"), (teammate, "Teammate"), (worker, "Worker")] {
            store.create_seat(project, seat, name, "role").unwrap();
        }
        let ask = |from: SeatId, to: SeatId, sender: Option<RunId>, settles: Option<TaskId>| {
            let task = TaskId::new();
            let pending = PendingMessage {
                id: MessageId::new(),
                seat: to,
                work: Some((project, task)),
                from_seat: from,
                text: "text".into(),
                display_text: None,
                created_at: Timestamp::now(),
                user_message: None,
            };
            let (text, label) = store
                .with_connection(|connection| {
                    framed_pending_text(&connection.transaction()?, &pending)
                })
                .unwrap();
            let work = CreateWorkInput {
                task,
                scope: hull_core::Scope::of_project(project),
                title: "Title".into(),
                outcome: "text".into(),
                done_condition: "Done".into(),
                owner: to,
                input: vec![
                    Message::new(pending.id, Role::User, vec![ContentBlock::Text { text }])
                        .with_sender_label(label),
                ],
            };
            let authority = sender.map(|run| (run, None));
            store
                .insert_pending_message_inner(
                    &pending,
                    Some((&work, None)),
                    authority,
                    settles,
                    None,
                )
                .unwrap();
            task
        };
        let start = |task| {
            let run = RunId::new();
            store
                .begin_run(&NewRun {
                    id: run,
                    target: RunTarget::Project { project, task },
                    seat: lead,
                    route_id: "route".into(),
                    model: "model".into(),
                })
                .unwrap();
            run
        };
        let claim = |run| {
            store
                .claim_waiting_messages(run, crate::AttemptId::FIRST)
                .unwrap()
        };
        let owed = |run| {
            store
                .open_requests(run, lead)
                .unwrap()
                .into_iter()
                .map(|request| (request.task, request.handed_off))
                .collect::<Vec<_>>()
        };
        let finish = |run| {
            store
                .finish_run(run, hull_core::RunState::Completed, lead, None)
                .unwrap();
        };
        let chat = |text: &str| {
            let task = TaskId::new();
            store
                .create_task_with_input(crate::CreateTaskWithInput {
                    project,
                    task,
                    title: "Chat".into(),
                    owner: lead,
                    input: vec![Message::from_text(Role::User, text)],
                })
                .unwrap();
            start(task)
        };

        let first = chat("start");
        let from_teammate = ask(teammate, lead, None, None);
        let from_hull = ask(SeatId::HULL_LEAD, lead, None, None);
        assert_eq!(claim(first).len(), 2);
        let passed_on = ask(lead, worker, Some(first), None);
        let question = ask(worker, lead, None, None);
        assert_eq!(claim(first).len(), 1);
        let waiting = [(from_teammate, true), (from_hull, true), (question, false)];
        assert_eq!(owed(first), waiting);
        finish(first);
        assert_eq!(owed(first), waiting);

        let second = chat("how is it going?");
        assert!(owed(second).is_empty());
        ask(worker, lead, None, Some(passed_on));
        assert_eq!(claim(second).len(), 1);
        let ready = [
            (from_teammate, false),
            (from_hull, false),
            (question, false),
        ];
        assert_eq!(owed(second), ready);
        finish(second);
        assert_eq!(owed(second), ready);
        // A restart before the answers were saved finds the turn that has them first.
        assert_eq!(store.unanswered_requests().unwrap()[0].0, second);
    }

    #[test]
    fn claiming_a_matching_message_records_it_once_in_the_running_request() {
        let (_directory, store) = open_store();
        let project = ProjectId::new();
        let seat = SeatId::new();
        let task = TaskId::new();
        store
            .create_project(project, "Project", std::path::Path::new("/project"))
            .unwrap();
        store.create_seat(project, seat, "Seat", "role").unwrap();
        store
            .create_task_with_input(crate::CreateTaskWithInput {
                project,
                task,
                title: "Task".into(),
                owner: seat,
                input: vec![Message::from_text(Role::User, "start")],
            })
            .unwrap();
        let run = RunId::new();
        store
            .begin_run(&NewRun {
                id: run,
                target: RunTarget::Project { project, task },
                seat,
                route_id: "route".into(),
                model: "model".into(),
            })
            .unwrap();
        let sender = SeatId::new();
        store
            .create_seat(project, sender, "Sender", "role")
            .unwrap();
        let pending = PendingMessage {
            id: MessageId::new(),
            seat,
            work: Some((project, TaskId::new())),
            from_seat: sender,
            text: "follow up".into(),
            display_text: None,
            created_at: Timestamp::now(),
            user_message: None,
        };
        store
            .create_task_with_input(crate::CreateTaskWithInput {
                project,
                task: pending.work.unwrap().1,
                title: "Reply".into(),
                owner: seat,
                input: vec![Message::new(
                    pending.id,
                    Role::User,
                    vec![ContentBlock::Text {
                        text: pending.text.clone(),
                    }],
                )],
            })
            .unwrap();
        store.insert_pending_message(&pending, None).unwrap();
        let delivery = pending.work.unwrap().1;
        let claim = || {
            store
                .claim_waiting_messages(run, crate::AttemptId::FIRST)
                .unwrap()
        };
        // A final answer to an earlier turn's request joins this one too.
        store
            .with_connection(|connection| {
                connection.execute(
                    "UPDATE tasks SET reply_message_id=?1 WHERE id=?2",
                    params![pending.id.to_string(), delivery.to_string()],
                )?;
                Ok(())
            })
            .unwrap();
        assert_eq!(claim()[0].id(), pending.id);
        assert!(claim().is_empty());
        assert!(store.pending_messages(Some(project)).unwrap().is_empty());
        assert_eq!(
            store.transcripts_for_run(run).unwrap()[0].message.id(),
            pending.id
        );
        store
            .finish_run(run, hull_core::RunState::Cancelled, seat, None)
            .unwrap();
        assert_eq!(store.pending_messages(Some(project)).unwrap(), [pending]);
    }
}
