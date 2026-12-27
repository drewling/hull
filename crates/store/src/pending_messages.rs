use crate::{CreateWorkInput, TransactionBehavior, work_creation::persist_create_work};
use crate::{Store, StoreError, parse_id, parse_timestamp, seat_view::timestamp_text};
use hull_core::{
    ContentBlock, Message, MessageId, ProjectId, Role, RunId, RunState, SeatId, TaskId, Timestamp,
};
use rusqlite::{Connection, OptionalExtension, Transaction, params};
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
    /// A saved user message, notice or continuation as read. Other rows are framed on delivery.
    pub user_message: Option<Message>,
    /// A finished command's result or an answered question, as saved; `user_message` reads it.
    pub context: Option<String>,
}

fn reply_is_waiting(connection: &Connection, to: SeatId, from: SeatId) -> Result<bool, StoreError> {
    Ok(connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM pending_messages reply
             JOIN tasks request ON request.reply_message_id=reply.id
             WHERE reply.seat_id=?1 AND reply.from_seat=?2 AND reply.claimed_run IS NULL)",
        params![to.to_string(), from.to_string()],
        |row| row.get(0),
    )?)
}

impl PendingMessage {
    /// Whether the user typed this message to its seat while the seat was busy.
    #[must_use]
    pub fn typed_by_user(&self) -> bool {
        self.user_message.is_some() && self.from_seat == self.seat && self.context.is_none()
    }
}

/// A request a running turn could be working for; see [`Store::turn_requests`].
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TurnRequest {
    /// The request's task; None for the user's.
    pub task: Option<TaskId>,
    /// Whether work counts for it when no request is named.
    pub own: bool,
    /// The sender's name, as `send_message` takes it, or `user`.
    pub from: String,
    /// What was asked; empty for the user's.
    pub text: String,
}

/// Whether a running turn's source work may be completed without another answer.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RunWorkCompletion {
    NotNeeded,
    AnswerNeeded,
    Ready,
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

/// Queues a finished command's result or an answered question for its seat, continuing
/// `source_run`'s work.
pub(crate) fn insert_continuation(
    transaction: &Transaction<'_>,
    (id, seat, task): (MessageId, SeatId, Option<TaskId>),
    context: &str,
    (source_run, decision): (Option<RunId>, Option<&str>),
) -> Result<(), StoreError> {
    transaction.execute(
        "INSERT INTO pending_messages(id,seat_id,task_id,from_seat,from_name,text,created_at,context,continues_run,decision_id)
         VALUES(?1,?2,?3,?2,(SELECT name FROM seats WHERE id=?2),'',?4,?5,?6,?7)",
        params![id.to_string(), seat.to_string(), task.map(|id| id.to_string()), timestamp_text(Timestamp::now()), context, source_run.map(|id| id.to_string()), decision],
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
        "SELECT text,display_text,created_at FROM pending_messages WHERE id=?1 AND seat_id=?2 AND from_seat=?2 AND task_id IS NULL AND context IS NULL",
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
        context: None,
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
    framed_for(
        transaction,
        pending.work.map(|(project, _)| project),
        pending,
    )
}

/// The text a recipient in `project` reads, naming the sender, and the sender's label.
fn framed_for(
    connection: &rusqlite::Connection,
    project: Option<ProjectId>,
    pending: &PendingMessage,
) -> Result<(String, String), StoreError> {
    let (sender, label) = sender_label(connection, project, pending.from_seat, Some(pending.id))?;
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

/// Turns progress that older versions held back for a later result into notices for Hull.
pub(crate) fn release_held_progress(
    transaction: &Transaction<'_>,
    hull: SeatId,
) -> Result<(), StoreError> {
    let rows = {
        let mut statement = transaction.prepare(
            "SELECT id,from_seat,text,display_text,created_at FROM pending_messages WHERE seat_id=?1 AND task_id IS NOT NULL AND is_notice=0 ORDER BY created_at,rowid",
        )?;
        let rows = statement.query_map([hull.to_string()], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, Option<String>>(3)?,
                row.get::<_, String>(4)?,
            ))
        })?;
        rows.collect::<Result<Vec<_>, _>>()?
    };
    for (id, from_seat, text, display_text, created_at) in rows {
        let progress = PendingMessage {
            id: parse_id(&id)?,
            seat: hull,
            work: None,
            from_seat: parse_id(&from_seat)?,
            text,
            display_text,
            created_at: parse_timestamp(&created_at)?,
            user_message: None,
            context: None,
        };
        let notice = framed_notice(transaction, None, &progress)?;
        transaction.execute(
            "UPDATE pending_messages SET task_id=NULL,is_notice=1,message_json=?2 WHERE id=?1",
            params![id, serde_json::to_string(&notice)?],
        )?;
        show_notice(transaction, hull, None, &notice)?;
    }
    Ok(())
}

/// A notice as its recipient in `project` reads it, framed with its sender.
fn framed_notice(
    transaction: &Transaction<'_>,
    project: Option<ProjectId>,
    pending: &PendingMessage,
) -> Result<Message, StoreError> {
    let (text, label) = framed_for(transaction, project, pending)?;
    let notice = Message::new(pending.id, Role::User, vec![ContentBlock::Text { text }])
        .with_sender_label(label);
    Ok(match &pending.display_text {
        Some(display) => notice.with_display_text(display.clone()),
        None => notice,
    })
}

/// Shows a notice in its seat's latest visible conversation and returns that run. A running turn
/// reads it at its next model call instead, so it never lands between a tool call and its result.
fn show_notice(
    transaction: &Transaction<'_>,
    seat: SeatId,
    project: Option<ProjectId>,
    notice: &Message,
) -> Result<Option<RunId>, StoreError> {
    let latest: Option<(String, bool)> = transaction
        .query_row(
            "SELECT r.id, r.state='running' FROM runs r WHERE r.seat_id=?1 AND r.project_id IS ?2
             AND NOT r.rewound AND NOT EXISTS(SELECT 1 FROM transcripts t WHERE t.run_id=r.id AND t.id<?3)
             AND (?3 >= 0 OR r.rowid >= -?3)
             ORDER BY (r.state='running') DESC, r.started_at DESC, r.rowid DESC LIMIT 1",
            params![
                seat.to_string(),
                project.map(|id| id.to_string()),
                crate::chat_reset::shown_from(transaction, seat)?
            ],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    let Some((run, false)) = latest else {
        return Ok(None);
    };
    let record = crate::runs::load_run(transaction, parse_id(&run)?)?;
    crate::transcript::insert_transcript(transaction, &record.context, record.attempt, notice)?;
    Ok(Some(record.context.run))
}

/// Shows the notices that reached `seat` after its finished turn's last model call.
pub(crate) fn show_unread_notices(
    transaction: &Transaction<'_>,
    seat: SeatId,
    project: Option<ProjectId>,
) -> Result<(), StoreError> {
    let unread = {
        let mut statement = transaction.prepare(
            "SELECT message_json FROM pending_messages WHERE seat_id=?1 AND is_notice=1
             AND task_id IS NULL AND claimed_run IS NULL ORDER BY created_at,rowid",
        )?;
        let rows = statement.query_map([seat.to_string()], |row| row.get::<_, String>(0))?;
        rows.collect::<Result<Vec<_>, _>>()?
    };
    for notice in unread {
        show_notice(transaction, seat, project, &serde_json::from_str(&notice)?)?;
    }
    Ok(())
}

/// Records that `reply` delivers the answer of each of `requests`. Returns false when other
/// messages already delivered all of them, so this one must not be sent again.
fn mark_delivered(
    transaction: &Transaction<'_>,
    reply: MessageId,
    requests: &[TaskId],
) -> Result<bool, StoreError> {
    let mut delivered = requests.is_empty();
    for request in requests {
        if transaction.execute(
            "UPDATE tasks SET reply_message_id=?2
             WHERE id=?1 AND reply IS NOT NULL AND reply_message_id IS NULL",
            params![request.to_string(), reply.to_string()],
        )? > 0
        {
            crate::runs::close_ended_task(transaction, *request)?;
            delivered = true;
        }
    }
    Ok(delivered)
}

/// The requests a running turn of `owner` is serving: task, requester and text.
fn working_requests(
    connection: &Connection,
    owner: SeatId,
) -> Result<Vec<(TaskId, SeatId, String)>, StoreError> {
    let mut statement = connection.prepare(
        "SELECT id,requester_seat,outcome FROM tasks
         WHERE owner=?1 AND status='working' ORDER BY rowid",
    )?;
    let mut rows = statement.query([owner.to_string()])?;
    let mut requests = Vec::new();
    while let Some(row) = rows.next()? {
        requests.push((
            parse_id(&row.get::<_, String>(0)?)?,
            parse_id(&row.get::<_, String>(1)?)?,
            row.get(2)?,
        ));
    }
    Ok(requests)
}

fn joined_tasks_in(connection: &Connection, run: RunId) -> Result<Vec<TaskId>, StoreError> {
    let mut statement = connection.prepare(
        "SELECT task_id FROM pending_messages WHERE claimed_run=?1 AND task_id IS NOT NULL
         ORDER BY created_at,rowid",
    )?;
    let rows = statement.query_map([run.to_string()], |row| row.get::<_, String>(0))?;
    rows.map(|row| parse_id(&row?)).collect()
}

/// The name `on_behalf_of` takes for a request's sender.
fn request_sender(connection: &Connection, requester: SeatId) -> Result<String, StoreError> {
    Ok(connection.query_row(
        "SELECT CASE WHEN project_id IS NULL THEN 'Hull' ELSE name END
         FROM seats WHERE id=?1",
        [requester.to_string()],
        |row| row.get(0),
    )?)
}

/// Work IDs for a joining request and its sender's earlier open ones, when that sender now has
/// several and its name no longer says which is meant.
fn shared_sender_note(
    connection: &Connection,
    owed: &[(TaskId, SeatId, String)],
) -> Result<Option<String>, StoreError> {
    let Some(((newest, requester, _), earlier)) = owed.split_last() else {
        return Ok(None);
    };
    let from = request_sender(connection, *requester)?;
    let mut same = Vec::new();
    for (task, requester, text) in earlier {
        if request_sender(connection, *requester)?.eq_ignore_ascii_case(&from) {
            let excerpt: String = text.trim().chars().take(80).collect();
            same.push(format!("work {task} ({excerpt:?})"));
        }
    }
    Ok((!same.is_empty()).then(|| {
        format!(
            "\n\nThis message is work {newest}. {from} also waits on {}. When you delegate or start a wake_on_exit command, set `on_behalf_of` to the work ID it is for.",
            same.join(", ")
        )
    }))
}

fn steered_delivery(
    transaction: &Transaction<'_>,
    row: PendingMessage,
    note: Option<String>,
) -> Result<Message, StoreError> {
    let (mut text, sender) = framed_pending_text(transaction, &row)?;
    let mut display = row.display_text;
    let mut path_context = None;
    if let Some((_, task)) = row.work {
        // The saved input may also carry a new seat's first brief.
        let input: Option<String> = transaction.query_row(
            "SELECT input_json FROM tasks WHERE id=?1",
            [task.to_string()],
            |row| row.get(0),
        )?;
        let input: Vec<Message> = serde_json::from_str(input.as_deref().unwrap_or("[]"))?;
        // A reply resumes its requester's task, whose saved input is the original request.
        if let [saved] = input.as_slice()
            && saved.id() == row.id
        {
            path_context = saved.path_context().cloned();
            if let [ContentBlock::Text { text: saved }] = saved.content() {
                text.clone_from(saved);
            }
        }
        display.get_or_insert_with(|| text.clone());
        text.push_str(STEERED_NOTE);
        text.extend(note);
    }
    let mut message = Message::new(row.id, Role::User, vec![ContentBlock::Text { text }])
        .with_sender_label(sender);
    if let Some(display) = display {
        message = message.with_display_text(display);
    }
    if let Some(path_context) = path_context {
        message = message.with_path_context(path_context);
    }
    Ok(message)
}

impl Store {
    /// Frames one saved seat message for its recipient without starting a run.
    ///
    /// # Errors
    /// Returns an error if the message or sender cannot be read.
    pub fn pending_seat_message(
        &self,
        project: ProjectId,
        message: MessageId,
    ) -> Result<Message, StoreError> {
        self.with_connection(|connection| {
            let transaction = connection.transaction()?;
            let pending = Self::read_pending(&transaction, Some(project), None, None)?
                .into_iter()
                .find(|pending| pending.id == message)
                .ok_or(StoreError::Run(crate::RunErrorKind::InvalidTransition))?;
            let continues: bool = transaction.query_row(
                "SELECT EXISTS(SELECT 1 FROM pending_messages pending
                 JOIN tasks request ON request.reply_message_id=pending.id
                 JOIN tasks resumed ON resumed.id=pending.task_id AND resumed.project_id=?2
                 LEFT JOIN runs source ON source.id=request.requester_run
                 WHERE pending.id=?1 AND pending.seat_id=request.requester_seat
                   AND pending.task_id IN (request.parent,source.task_id))
                 -- An addition (`adds_to`), or a change to the requester's open request.
                 OR EXISTS(SELECT 1 FROM pending_messages pending
                     JOIN tasks task ON task.id=pending.task_id
                     WHERE pending.id=?1 AND pending.from_seat=task.requester_seat)",
                params![message.to_string(), project.to_string()],
                |row| row.get(0),
            )?;
            if !continues {
                return Err(StoreError::Run(crate::RunErrorKind::InvalidTransition));
            }
            let (text, label) = framed_pending_text(&transaction, &pending)?;
            let mut framed = Message::new(message, Role::User, vec![ContentBlock::Text { text }])
                .with_sender_label(label);
            if let Some(display) = pending.display_text {
                framed = framed.with_display_text(display);
            }
            transaction.commit()?;
            Ok(framed)
        })
    }

    /// Records an informational message without creating work, settling `settles` with it unless
    /// another reply already did. Returns the finished run that shows it; a running turn reads it
    /// at its next model call.
    ///
    /// # Errors
    /// Returns an error if the sender is no longer live, the recipient is outside the stated
    /// scope, or the message cannot be saved.
    pub fn insert_notice(
        &self,
        message: &PendingMessage,
        project: Option<ProjectId>,
        authority: Option<(RunId, Option<&str>)>,
        settles: &[TaskId],
    ) -> Result<Option<RunId>, StoreError> {
        self.insert_notice_inner(message, project, authority, settles, None)
    }

    /// Records an urgent notice against the recipient's exact active project run.
    ///
    /// # Errors
    /// Returns an error if the run is no longer active, or the notice cannot be saved.
    pub fn insert_interrupt_notice(
        &self,
        message: &PendingMessage,
        project: ProjectId,
        authority: Option<(RunId, Option<&str>)>,
        active_run: RunId,
    ) -> Result<(), StoreError> {
        self.insert_notice_inner(message, Some(project), authority, &[], Some(active_run))
            .map(|_| ())
    }

    fn insert_notice_inner(
        &self,
        message: &PendingMessage,
        project: Option<ProjectId>,
        authority: Option<(RunId, Option<&str>)>,
        settles: &[TaskId],
        active_run: Option<RunId>,
    ) -> Result<Option<RunId>, StoreError> {
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some((run, _)) = authority {
                crate::runs::validate_live_message_sender(&transaction, run, message.from_seat)?;
            }
            if message.work.is_some() || message.user_message.is_some() {
                return Err(StoreError::Run(crate::RunErrorKind::InvalidTransition));
            }
            if let Some(project) = project {
                crate::work_validation::validate_active_project(&transaction, project)?;
                crate::work_validation::validate_seat_membership(
                    &transaction,
                    project,
                    message.seat,
                )?;
                if let Some((_, Some(name))) = authority {
                    unique_project_seat(&transaction, project, name, Some(message.seat))?;
                }
            } else {
                if authority.is_some_and(|(_, name)| name.is_some()) {
                    return Err(StoreError::Team(crate::TeamErrorKind::SeatNotFound));
                }
                crate::seat_view::validate_seat_scope(&transaction, None, message.seat)?;
            }
            let task = if let Some(run) = active_run {
                let record = crate::runs::load_run(&transaction, run)?;
                if record.state != RunState::Running
                    || record.context.owner != message.seat
                    || record.context.project() != project
                {
                    return Err(StoreError::Run(crate::RunErrorKind::InvalidTransition));
                }
                Some(
                    record
                        .context
                        .task()
                        .ok_or(StoreError::Run(crate::RunErrorKind::InvalidTransition))?,
                )
            } else {
                None
            };
            if !mark_delivered(&transaction, message.id, settles)? {
                return Ok(None);
            }
            let notice = framed_notice(&transaction, project, message)?;
            let shown = show_notice(&transaction, message.seat, project, &notice)?;
            insert_pending_in_transaction(&transaction, message, task)?;
            transaction.execute(
                "UPDATE pending_messages SET is_notice=1,message_json=?2 WHERE id=?1",
                params![message.id.to_string(), serde_json::to_string(&notice)?],
            )?;
            transaction.commit()?;
            Ok(shown)
        })
    }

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
                     AND claimed_run IS NULL AND message_json IS NOT NULL AND is_notice=0 AND context IS NULL
                     RETURNING message_json",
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
            transaction.execute("UPDATE runs SET user_joined=1 WHERE id=?1", [run.to_string()])?;
            transaction.commit()?;
            Ok(message.clone())
        })
    }

    /// Whether something is saved for the running turn's next model call; see
    /// [`Store::claim_waiting_messages`].
    ///
    /// # Errors
    /// Returns an error when the turn or its messages cannot be read.
    pub fn has_waiting_messages(&self, run: RunId) -> Result<bool, StoreError> {
        self.with_connection(|connection| {
            let record = crate::runs::load_run(connection, run)?;
            Ok(record.state == RunState::Running
                && !Self::waiting_messages(connection, &record.context)?.is_empty())
        })
    }

    fn waiting_messages(
        connection: &Connection,
        context: &crate::RunContext,
    ) -> Result<Vec<PendingMessage>, StoreError> {
        let mut waiting =
            Self::read_pending(connection, context.project(), Some(context.owner), None)?;
        // A command's result joins only the turn that started the command, or one already reading
        // that turn's results. Anything else, a routine run included, gets a turn of its own.
        let mut statement = connection.prepare(
            "SELECT id FROM pending_messages WHERE context IS NOT NULL AND (decision_id IS NOT NULL
                 OR continues_run IS NULL
                 OR continues_run IS NOT ?1
                     AND continues_run IS NOT (SELECT continues_run FROM runs WHERE id=?1))",
        )?;
        let later = statement
            .query_map([context.run.to_string()], |row| row.get::<_, String>(0))?
            .collect::<Result<std::collections::HashSet<_>, _>>()?;
        waiting.retain(|message| !later.contains(&message.id.to_string()));
        Ok(waiting)
    }

    /// Attaches everything saved for a seat to its running turn, oldest first, except what the user
    /// queued and continuations of other turns. Each request keeps its own task and requester.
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
            let pending = Self::waiting_messages(&transaction, &context)?;
            if pending.is_empty() {
                transaction.commit()?;
                return Ok(Vec::new());
            }
            // What the turn owes so far, so a joining request can say when its sender now has two.
            let mut owed = working_requests(&transaction, context.owner)?;
            let mut claimed = Vec::with_capacity(pending.len());
            for mut row in pending {
                let message = match row.user_message.take() {
                    Some(saved) => {
                        if let (Some(_), Some((_, task))) = (&row.context, row.work) {
                            crate::requests::start(&transaction, task)?;
                        }
                        saved
                    }
                    None => {
                        let mut note = None;
                        if let Some((_, task)) = row.work
                            && !owed.iter().any(|(known, ..)| *known == task)
                        {
                            crate::requests::start(&transaction, task)?;
                            if let Some(request) = working_requests(&transaction, context.owner)?
                                .into_iter()
                                .find(|(known, ..)| *known == task)
                            {
                                owed.push(request);
                                note = shared_sender_note(&transaction, &owed)?;
                            }
                        }
                        steered_delivery(&transaction, row, note)?
                    }
                };
                transaction.execute(
                    "UPDATE pending_messages SET claimed_run=?1 WHERE id=?2",
                    params![run.to_string(), message.id().to_string()],
                )?;
                crate::transcript::insert_transcript(&transaction, &context, attempt, &message)?;
                claimed.push(message);
            }
            transaction.commit()?;
            Ok(claimed)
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

    /// Every queued result, answer or routine run that can start, oldest first: its source turn has
    /// ended and its task is not blocked.
    ///
    /// # Errors
    /// Returns an error if the read fails or a stored value is malformed.
    pub fn ready_continuations(&self) -> Result<Vec<PendingMessage>, StoreError> {
        self.with_connection(|connection| {
            let ready = {
                let mut statement = connection.prepare(
                    "SELECT queued.id,seats.project_id FROM pending_messages queued
                     JOIN seats ON seats.id=queued.seat_id
                     WHERE queued.context IS NOT NULL AND queued.claimed_run IS NULL
                         AND NOT EXISTS(SELECT 1 FROM runs
                             WHERE id=queued.continues_run AND state='running')
                         AND NOT EXISTS(SELECT 1 FROM tasks
                             WHERE id=queued.task_id AND blocked_reason IS NOT NULL)
                     ORDER BY queued.created_at,queued.rowid",
                )?;
                let rows = statement.query_map([], |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?))
                })?;
                rows.collect::<Result<Vec<_>, _>>()?
            };
            let mut queued = std::collections::HashMap::new();
            let mut messages = Vec::with_capacity(ready.len());
            for (id, project) in ready {
                let project = project.as_deref().map(parse_id).transpose()?;
                if let std::collections::hash_map::Entry::Vacant(entry) = queued.entry(project) {
                    entry.insert(Self::read_pending(connection, project, None, None)?);
                }
                let id: MessageId = parse_id(&id)?;
                messages.extend(
                    queued[&project]
                        .iter()
                        .find(|message| message.id == id)
                        .cloned(),
                );
            }
            Ok(messages)
        })
    }

    /// Records a message and, for a project seat, the request it makes: the task that will
    /// receive it, sent for the work `work` names, in one transaction.
    ///
    /// # Errors
    /// Returns an error if the seat does not exist or the write fails.
    pub fn insert_pending_message(
        &self,
        message: &PendingMessage,
        work: Option<(&CreateWorkInput, Option<TaskId>)>,
    ) -> Result<(), StoreError> {
        self.insert_pending_message_inner(message, work, None, &[], false)
            .map(|_| ())
    }

    /// Records a message only while its sender's run still owns its project.
    /// When named, revalidates the recipient's unique project name in the same transaction.
    /// Returns false when an unread reply makes a duplicate request unnecessary.
    ///
    /// # Errors
    /// Returns an error if the run, sender or target is invalid, or persistence fails.
    pub fn insert_pending_message_for_run(
        &self,
        message: &PendingMessage,
        work: Option<(&CreateWorkInput, Option<TaskId>)>,
        authority: (RunId, Option<&str>),
        reject_reply_waiting: bool,
    ) -> Result<bool, StoreError> {
        self.insert_pending_message_inner(message, work, Some(authority), &[], reject_reply_waiting)
    }

    /// Records the one automatic reply which delivers the answers of `requests`. Returns false
    /// when other messages already delivered all of them.
    ///
    /// # Errors
    /// Returns an error if persistence fails.
    pub fn insert_final_reply_message(
        &self,
        message: &PendingMessage,
        requests: &[TaskId],
    ) -> Result<bool, StoreError> {
        self.insert_pending_message_inner(message, None, None, requests, false)
    }

    fn insert_pending_message_inner(
        &self,
        message: &PendingMessage,
        work: Option<(&CreateWorkInput, Option<TaskId>)>,
        authority: Option<(RunId, Option<&str>)>,
        settles: &[TaskId],
        reject_reply_waiting: bool,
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
            if reject_reply_waiting
                && reply_is_waiting(&transaction, message.from_seat, message.seat)?
            {
                return Ok(false);
            }
            // A seat's message bound to work it does not create changes an assignment, which
            // must still be open and from this sender.
            if authority.is_some()
                && work.is_none()
                && let Some((_, task)) = message.work
                && !transaction.query_row(
                    "SELECT EXISTS(SELECT 1 FROM tasks WHERE id=?1 AND owner=?2
                         AND requester_seat=?3 AND status IN ('waiting','working'))",
                    params![
                        task.to_string(),
                        message.seat.to_string(),
                        message.from_seat.to_string()
                    ],
                    |row| row.get::<_, bool>(0),
                )?
            {
                return Err(StoreError::Work(crate::WorkErrorKind::NotFound));
            }
            if !mark_delivered(&transaction, message.id, settles)? {
                return Ok(false);
            }
            if let Some((work, parent)) = work {
                if message.work != Some((work.scope.project(), work.task))
                    || message.seat != work.owner
                {
                    return Err(StoreError::Work(
                        crate::WorkErrorKind::InvalidExecutionInput,
                    ));
                }
                // The task starts from exactly this message, framed with its sender as it is now.
                let (text, sender) = framed_pending_text(&transaction, message)?;
                let mut framed =
                    Message::new(message.id, Role::User, vec![ContentBlock::Text { text }]);
                if let Some(display) = &message.display_text {
                    framed = framed.with_display_text(display.clone());
                }
                // The folder its links resolve against is the recipient's, which Runtime reads.
                if let Some(context) = work.input.first().and_then(Message::path_context) {
                    framed = framed.with_path_context(context.clone());
                }
                if work.input != [framed.with_sender_label(sender)] {
                    return Err(StoreError::Work(
                        crate::WorkErrorKind::InvalidExecutionInput,
                    ));
                }
                // Work sent back to whoever asked for it does not hold that request open.
                let parent: Option<(String, bool, bool)> = transaction
                    .query_row(
                        "SELECT id,status IS NOT NULL,delivery_requested FROM tasks
                         WHERE id=?1 AND requester_seat IS NOT ?2",
                        params![
                            parent.map(|task| task.to_string()),
                            message.seat.to_string()
                        ],
                        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                    )
                    .optional()?;
                // A Hull-chat run has no source task. Its first persisted user turn is the
                // durable authority for an explicit user request sent to a project lead.
                // Other host activity (wakes, notices, and agent messages) has no such turn.
                let delivery_requested = match authority {
                    Some((run, _)) => run_has_direct_user_turn(&transaction, run)?,
                    None => false,
                } || parent
                    .as_ref()
                    .is_some_and(|(_, request, delivery)| *request && *delivery);
                persist_create_work(&transaction, work, delivery_requested)?;
                transaction.execute(
                    "UPDATE tasks SET requester_seat=?2,parent=?3,requester_run=?4,
                     status=CASE WHEN owner<>?2 THEN 'waiting' END WHERE id=?1",
                    params![
                        work.task.to_string(),
                        message.from_seat.to_string(),
                        parent.map(|(task, ..)| task),
                        authority.map(|(run, _)| run.to_string())
                    ],
                )?;
            }
            insert_pending_in_transaction(
                &transaction,
                message,
                message.work.map(|(_, task)| task),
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
    /// runs the caller cancelled. Answers waiting for those seats are marked cancelled and their
    /// background commands stop waking them. Nothing here starts again, even after a relaunch.
    /// Returns how many messages and commands were stopped.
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
            let seats = "SELECT id FROM seats WHERE project_id=?1 AND (?2 IS NULL OR id=?2)";
            let arguments = params![
                project.to_string(),
                seat.map(|seat| seat.to_string()),
                serde_json::to_string(stopped_tasks)?,
            ];
            // Stop every waiting request the Stop covers before a stopped child closes it. Its
            // earlier interim text must not become the answer while the team stops.
            transaction.execute(
                &format!(
                    "UPDATE tasks SET status='stopped' WHERE project_id=?1 AND status='waiting'
                     AND owner IN ({seats}) AND NOT EXISTS (SELECT 1 FROM decisions
                         JOIN runs ON runs.id=source_run_id
                         WHERE runs.task_id=tasks.id AND decisions.state='open')"
                ),
                &arguments[..2],
            )?;
            // A composer follow-up or a prior stop pass can share the active task. The run must end first.
            let cancelled = transaction
                .prepare(&format!(
                    "UPDATE tasks SET state='cancelled', revision=revision+1
                    WHERE project_id=?1 AND state='pending' AND id IN (
                        SELECT task_id FROM pending_messages WHERE seat_id IN ({seats})
                        UNION SELECT value FROM json_each(?3)
                        -- A request waiting on others stops too; one waiting on the user keeps
                        -- its question.
                        UNION SELECT id FROM tasks waiting WHERE owner IN ({seats})
                            AND status='waiting' AND NOT EXISTS (SELECT 1 FROM decisions
                                JOIN runs ON runs.id=source_run_id
                                WHERE runs.task_id=waiting.id AND decisions.state='open')
                    )
                    AND NOT EXISTS (SELECT 1 FROM runs WHERE task_id=tasks.id AND state='running')
                    RETURNING id"
                ))?
                .query_map(arguments, |row| row.get::<_, String>(0))?
                .collect::<Result<Vec<_>, _>>()?;
            transaction.execute(
                &format!(
                    "UPDATE decisions SET continuation_stop='cancelled' WHERE decision_id IN (
                    SELECT decision_id FROM pending_messages WHERE seat_id IN ({seats}))"
                ),
                &arguments[..2],
            )?;
            let commands =
                crate::background_commands::stop_seat_commands(&transaction, project, seat)?;
            let messages = transaction.execute(
                &format!("DELETE FROM pending_messages WHERE is_notice=0 AND seat_id IN ({seats})"),
                &arguments[..2],
            )?;
            for task in cancelled {
                crate::runs::close_ended_task(&transaction, parse_id(&task)?)?;
            }
            transaction.commit()?;
            Ok(messages + commands)
        })
    }

    /// Every request a running turn could be working for: the user's, when the turn owes no
    /// teammate of its own or their message joined it, then each open request, its own first.
    ///
    /// # Errors
    /// Returns an error if the read fails or a stored ID is malformed.
    pub fn turn_requests(&self, run: RunId, owner: SeatId) -> Result<Vec<TurnRequest>, StoreError> {
        self.with_connection(|connection| {
            let own = crate::runs::load_run(connection, run)?.context.task();
            let user_joined: bool = connection.query_row(
                "SELECT user_joined FROM runs WHERE id=?1",
                [run.to_string()],
                |row| row.get(0),
            )?;
            let mut requests = working_requests(connection, owner)?;
            requests.sort_by_key(|(task, ..)| Some(*task) != own);
            let own_is_open = requests.iter().any(|(task, ..)| Some(*task) == own);
            let mut turn = Vec::new();
            if !own_is_open || user_joined {
                turn.push(TurnRequest {
                    task: None,
                    own: !own_is_open,
                    from: "user".to_owned(),
                    text: String::new(),
                });
            }
            for (task, requester, text) in requests {
                turn.push(TurnRequest {
                    task: Some(task),
                    own: Some(task) == own,
                    from: request_sender(connection, requester)?,
                    text,
                });
            }
            Ok(turn)
        })
    }

    /// The tasks of the messages that joined this running turn.
    ///
    /// # Errors
    /// Returns an error if the read fails or a stored ID is malformed.
    pub fn joined_tasks(&self, run: RunId) -> Result<Vec<TaskId>, StoreError> {
        self.with_connection(|connection| joined_tasks_in(connection, run))
    }

    /// Reads the completion state of the source work, and of what joined it, once for both an
    /// empty-response reminder and final persistence.
    ///
    /// # Errors
    /// Returns an error when the run, work, or reply obligation cannot be read.
    pub fn run_work_completion(
        &self,
        project: ProjectId,
        task: TaskId,
        run: RunId,
        attempt: crate::AttemptId,
        owner: SeatId,
    ) -> Result<RunWorkCompletion, StoreError> {
        let completes_own = self.work_needs_completion(project, task, owner)?
            && match self.run_source_task(run, attempt, owner) {
                Ok(source) => source == Some(task),
                Err(StoreError::Work(crate::WorkErrorKind::WrongOwner)) => false,
                Err(error) => return Err(error),
            };
        if !completes_own && self.joined_tasks(run)?.is_empty() {
            return Ok(RunWorkCompletion::NotNeeded);
        }
        let ready = self.with_connection(|connection| {
            if !working_requests(connection, owner)?.is_empty() {
                return Ok(false);
            }
            if !completes_own {
                return Ok(true);
            }
            // The work only delivered an answer to its owner, so a turn with nothing to add ends it.
            Ok(connection.query_row(
                "SELECT EXISTS(SELECT 1 FROM tasks WHERE id=?1 AND owner=?2
                     AND requester_seat IS NOT NULL
                     AND (status IS NULL OR status IN ('answered','failed')))",
                params![task.to_string(), owner.to_string()],
                |row| row.get(0),
            )?)
        })?;
        Ok(if ready {
            RunWorkCompletion::Ready
        } else {
            RunWorkCompletion::AnswerNeeded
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

    /// Lists projects that have messages waiting for delivery.
    ///
    /// # Errors
    /// Returns an error if the read fails or a row is malformed.
    pub fn projects_with_pending_messages(&self) -> Result<Vec<ProjectId>, StoreError> {
        self.with_connection(|connection| {
            let mut statement = connection.prepare(
                "SELECT DISTINCT seats.project_id FROM pending_messages JOIN seats ON seats.id = pending_messages.seat_id WHERE seats.project_id IS NOT NULL AND (pending_messages.is_notice=0 OR pending_messages.task_id IS NOT NULL)",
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
        self.with_connection(|connection| Self::read_pending(connection, project, None, None))
    }

    pub(crate) fn read_pending(
        connection: &rusqlite::Connection,
        project: Option<ProjectId>,
        waiting_for: Option<SeatId>,
        claimed_run: Option<RunId>,
    ) -> Result<Vec<PendingMessage>, StoreError> {
        let mut statement = connection.prepare(
                "SELECT pending_messages.id, pending_messages.seat_id, pending_messages.task_id, pending_messages.from_seat, pending_messages.text, pending_messages.display_text, pending_messages.created_at, pending_messages.message_json, pending_messages.context
                 FROM pending_messages JOIN seats ON seats.id = pending_messages.seat_id
                 WHERE seats.project_id IS ?1 AND claimed_run IS ?3 AND (is_notice=0 OR (?2 IS NOT NULL AND task_id IS NULL) OR (?2 IS NULL AND task_id IS NOT NULL))
                 AND NOT (seats.project_id IS NULL AND pending_messages.task_id IS NOT NULL)
                 -- What the user queued and Hull's triage keep their own turn and its checks.
                 AND (?2 IS NULL OR (pending_messages.seat_id=?2 AND ((is_notice=1 AND task_id IS NULL) OR (message_json IS NULL
                    AND (pending_messages.from_seat<>?2 OR context IS NOT NULL)))))
                 ORDER BY pending_messages.created_at, pending_messages.rowid",
            )?;
        let rows = statement.query_map(
            params![
                project.map(|id| id.to_string()),
                waiting_for.map(|seat| seat.to_string()),
                claimed_run.map(|run| run.to_string()),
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
                    row.get::<_, Option<String>>(8)?,
                ))
            },
        )?;
        let mut messages = Vec::new();
        for row in rows {
            let (id, seat, task, from_seat, text, display_text, created_at, message, context) =
                row?;
            let id = parse_id(&id)?;
            // A result or answer is saved as data; anything already framed as a message.
            let user_message = match message {
                Some(message) => Some(serde_json::from_str(&message)?),
                None => context
                    .as_deref()
                    .map(|context| Message::continuation(id, context)),
            };
            messages.push(PendingMessage {
                id,
                seat: parse_id(&seat)?,
                work: project.zip(task.as_deref().map(parse_id).transpose()?),
                from_seat: parse_id(&from_seat)?,
                text,
                display_text,
                created_at: parse_timestamp(&created_at)?,
                user_message,
                context,
            });
        }
        Ok(messages)
    }
}

/// Whether a host run was started from a direct user turn, rather than a wake or a teammate
/// message. A continuation carries on another run and reads as a user turn, so it is excluded; a
/// direct initial turn is persisted at sequence one.
fn run_has_direct_user_turn(transaction: &Transaction<'_>, run: RunId) -> Result<bool, StoreError> {
    let message: Option<String> = transaction
        .query_row(
            "SELECT transcript.message_json
             FROM runs
             JOIN transcripts transcript ON transcript.run_id=runs.id
             WHERE runs.id=?1 AND runs.project_id IS NULL
               AND transcript.sequence=1 AND transcript.attempt=1 AND NOT transcript.rewound
               AND runs.continues_run IS NULL
             ORDER BY transcript.id LIMIT 1",
            [run.to_string()],
            |row| row.get(0),
        )
        .optional()?;
    let Some(message) = message else {
        return Ok(false);
    };
    let message: Message = serde_json::from_str(&message)?;
    Ok(message.role() == Role::User && message.sender_label().is_none())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{
        add_project, add_seat, begin_run, framed_work, open_store, pending, scalar, sql,
    };
    use hull_core::{CreateWorkInput, NewRun, RunTarget, SeatId, TaskId, TaskState};

    #[test]
    fn host_user_message_marks_only_its_delegated_project_work_for_delivery() {
        let (_directory, store) = open_store();
        let project = add_project(&store);
        let recipient = add_seat(&store, project, "Lead");
        let host_run = |id| NewRun {
            id,
            target: RunTarget::Host,
            seat: SeatId::HULL_LEAD,
            route_id: "route".into(),
            model: "model".into(),
        };
        let delegate = |run, text| {
            let task = TaskId::new();
            let message = pending(recipient, SeatId::HULL_LEAD, Some((project, task)), text);
            let work = framed_work(&store, &message);
            store
                .insert_pending_message_for_run(&message, Some((&work, None)), (run, None), false)
                .unwrap();
            task
        };

        let user_run = RunId::new();
        let user_turn = Message::from_text(Role::User, "Ask the project lead for a weekly report.");
        store
            .admit_generate(
                &host_run(user_run),
                crate::GenerateAdmissionOptions {
                    initial_user_turn: Some(&user_turn),
                    ..Default::default()
                },
            )
            .unwrap();
        let delegated = delegate(user_run, "Create the requested report routine.");
        store.reserve_command(None, user_run, "build").unwrap();
        store
            .finish_run(user_run, RunState::Completed, SeatId::HULL_LEAD, None)
            .unwrap();

        // A shell completion wakes Hull with a user-role continuation that is not the user.
        let context = r#"{"kind":"shell_completion","results":[{"result":{"task_id":"build"}}]}"#;
        store
            .finish_commands(SeatId::HULL_LEAD, user_run, &["build".into()], context)
            .unwrap();
        let queued = store.ready_continuations().unwrap().remove(0);
        let wake_run = RunId::new();
        store
            .admit_generate(
                &host_run(wake_run),
                crate::GenerateAdmissionOptions {
                    initial_user_turn: queued.user_message.as_ref(),
                    pending_message: Some(&queued),
                },
            )
            .unwrap();
        let internal = delegate(wake_run, "Perform internal housekeeping.");

        for (task, requested) in [(delegated, true), (internal, false)] {
            let marked = "SELECT delivery_requested=?2 FROM tasks WHERE id=?1";
            let row = params![task.to_string(), requested];
            assert!(scalar::<bool>(&store, marked, row));
        }
    }

    #[test]
    fn notice_is_queued_or_appended_without_work() {
        let (directory, store) = open_store();
        let database = directory.path().join("store.sqlite3");
        let project = add_project(&store);
        let sender = add_seat(&store, project, "Sender");
        let recipient = add_seat(&store, project, "Recipient");
        let run = begin_run(&store, RunTarget::Host, SeatId::HULL_LEAD);
        let notice = pending(recipient, SeatId::HULL_LEAD, None, "update");
        assert_eq!(
            store
                .insert_notice(&notice, Some(project), Some((run, None)), &[])
                .unwrap(),
            None
        );
        assert!(store.pending_messages(Some(project)).unwrap().is_empty());
        drop(store);
        let store = Store::open(&database).unwrap();
        let queued = "SELECT count(*) FROM pending_messages WHERE id=?1 AND is_notice=1";
        assert_eq!(scalar::<i64>(&store, queued, [notice.id.to_string()]), 1);
        let task = TaskId::new();
        let message = pending(recipient, sender, Some((project, task)), "start work");
        let work = framed_work(&store, &message);
        let initial = work.input[0].clone();
        store
            .insert_pending_message(&message, Some((&work, None)))
            .unwrap();
        let admitted = NewRun {
            id: RunId::new(),
            target: RunTarget::Project { project, task },
            seat: recipient,
            route_id: "route".into(),
            model: "model".into(),
        };
        store
            .admit_generate(
                &admitted,
                crate::GenerateAdmissionOptions {
                    initial_user_turn: Some(&initial),
                    pending_message: Some(&message),
                },
            )
            .unwrap();
        let transcript = store.transcripts_for_run(admitted.id).unwrap();
        assert_eq!(
            transcript
                .iter()
                .map(|entry| entry.message.id())
                .collect::<Vec<_>>(),
            vec![initial.id(), notice.id]
        );
        let mut update = notice.clone();
        update.id = MessageId::new();
        update.from_seat = sender;
        // A running turn reads it at its next model call, not mid tool call.
        assert_eq!(
            store
                .insert_notice(&update, Some(project), None, &[])
                .unwrap(),
            None
        );
        let claimed = store
            .claim_waiting_messages(admitted.id, crate::AttemptId::FIRST)
            .unwrap();
        assert_eq!(claimed.len(), 1);
        assert_eq!(claimed[0].id(), update.id);
        assert_eq!(claimed[0].sender_label(), Some("Project / Sender"));
        assert!(
            store
                .claim_waiting_messages(admitted.id, crate::AttemptId::FIRST)
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            store
                .transcripts_for_run(admitted.id)
                .unwrap()
                .iter()
                .filter(|entry| entry.message.id() == update.id)
                .count(),
            1
        );
        let mut urgent = update.clone();
        urgent.id = MessageId::new();
        assert!(
            store
                .insert_interrupt_notice(&urgent, project, None, RunId::new())
                .is_err()
        );
        store
            .insert_interrupt_notice(&urgent, project, None, admitted.id)
            .unwrap();
        let queued = store.pending_messages(Some(project)).unwrap();
        assert_eq!(queued.len(), 1);
        assert_eq!(queued[0].work, Some((project, task)));
        assert_eq!(queued[0].user_message.as_ref().unwrap().id(), urgent.id);
        assert!(
            store
                .claim_waiting_messages(admitted.id, crate::AttemptId::FIRST)
                .unwrap()
                .is_empty()
        );
        drop(store);
        let store = Store::open(&database).unwrap();
        assert_eq!(store.transcripts_for_run(admitted.id).unwrap().len(), 3);
        assert_eq!(
            store.pending_messages(Some(project)).unwrap()[0].id,
            urgent.id
        );
        let run = begin_run(&store, RunTarget::Host, SeatId::HULL_LEAD);
        store
            .finish_run(run, RunState::Completed, SeatId::HULL_LEAD, None)
            .unwrap();
        let mut visible = notice.clone();
        visible.id = MessageId::new();
        visible.seat = SeatId::HULL_LEAD;
        assert_eq!(
            store.insert_notice(&visible, None, None, &[]).unwrap(),
            Some(run)
        );
        assert_eq!(
            store.transcripts_for_run(run).unwrap()[0].message.id(),
            visible.id
        );
    }

    #[test]
    fn hull_reads_each_saved_answer_once() {
        let (_directory, store) = open_store();
        let project = add_project(&store);
        let sender = add_seat(&store, project, "Seat");
        let seat = SeatId::HULL_LEAD;
        let run = begin_run(&store, RunTarget::Host, seat);
        let tasks = [TaskId::new(), TaskId::new(), TaskId::new(), TaskId::new()];
        let replies = tasks.map(|task| {
            store
                .create_task_with_input(crate::CreateTaskWithInput {
                    project,
                    task,
                    title: "Task".into(),
                    owner: sender,
                    input: vec![Message::from_text(Role::User, "check")],
                })
                .unwrap();
            sql(
                &store,
                "UPDATE tasks SET requester_seat=?1,status='answered',reply='result' WHERE id=?2",
                params![seat.to_string(), task.to_string()],
            );
            pending(seat, sender, None, "result")
        });
        for i in [0, 1, 3] {
            assert!(
                store
                    .insert_final_reply_message(&replies[i], &[tasks[i]])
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
            [replies[0].id, replies[1].id, replies[3].id,]
        );
        assert!(claim().is_empty());
        assert!(
            store
                .insert_final_reply_message(&replies[2], &[tasks[2]])
                .unwrap()
        );
        let received = claim();
        assert_eq!(
            received.iter().map(Message::id).collect::<Vec<_>>(),
            [replies[2].id]
        );
        assert!(claim().is_empty());
        assert!(store.pending_messages(None).unwrap().is_empty());
        assert_eq!(
            store
                .finish_run(run, hull_core::RunState::Cancelled, seat, None)
                .unwrap(),
            replies
        );
        assert_eq!(store.pending_messages(None).unwrap(), replies);
    }

    /// Everything saved for a busy seat joins its turn, whoever sent it and whatever it is for,
    /// and each request keeps its own status and answer.
    #[test]
    fn unrelated_requests_join_the_running_turn_and_are_each_answered() {
        let (_directory, store) = open_store();
        let project = add_project(&store);
        let [lead, teammate, other] =
            ["Lead", "Teammate", "Other"].map(|name| add_seat(&store, project, name));
        let ask = |from: SeatId, to: SeatId, parent: Option<TaskId>| {
            let task = TaskId::new();
            let message = pending(to, from, Some((project, task)), "text");
            let work = framed_work(&store, &message);
            store
                .insert_pending_message(&message, Some((&work, parent)))
                .unwrap();
            (task, message, work)
        };
        let admit = |(task, message, work): &(TaskId, PendingMessage, CreateWorkInput)| {
            let run = NewRun {
                id: RunId::new(),
                target: RunTarget::Project {
                    project,
                    task: *task,
                },
                seat: message.seat,
                route_id: "route".into(),
                model: "model".into(),
            };
            store
                .admit_generate(
                    &run,
                    crate::GenerateAdmissionOptions {
                        initial_user_turn: Some(&work.input[0]),
                        pending_message: Some(message),
                    },
                )
                .unwrap();
            run.id
        };
        let claim = |run| {
            store
                .claim_waiting_messages(run, crate::AttemptId::FIRST)
                .unwrap()
        };
        let status = |task: TaskId| {
            scalar::<String>(
                &store,
                "SELECT status FROM tasks WHERE id=?1",
                [task.to_string()],
            )
        };
        let finish = |run, seat, task| {
            store
                .finish_run_completing_work(
                    run,
                    seat,
                    crate::AttemptId::FIRST,
                    task,
                    "Done.".into(),
                    &[],
                    None,
                )
                .unwrap()
        };

        let first = ask(teammate, lead, None);
        let own = first.0;
        let run = admit(&first);
        assert_eq!(status(own), "working");
        assert!(!store.has_waiting_messages(run).unwrap());
        let joined = [
            ask(teammate, lead, None).0,
            ask(other, lead, None).0,
            ask(SeatId::HULL_LEAD, lead, None).0,
        ];
        assert_eq!(status(joined[0]), "waiting");
        assert!(store.has_waiting_messages(run).unwrap());
        let read = claim(run);
        assert_eq!(read.len(), 3);
        // The teammate now has two requests here, so only its second one has to name them.
        let named: Vec<_> = read
            .iter()
            .map(|message| format!("{message:?}").contains(&format!("work {own}")))
            .collect();
        assert_eq!(named, [true, false, false]);
        assert!(claim(run).is_empty(), "each arrives once");
        assert_eq!(store.joined_tasks(run).unwrap(), joined);
        assert_eq!(
            store
                .turn_requests(run, lead)
                .unwrap()
                .iter()
                .map(|request| request.task)
                .collect::<Vec<_>>(),
            [Some(own), Some(joined[0]), Some(joined[1]), Some(joined[2])]
        );
        finish(run, lead, own);
        for task in [own].into_iter().chain(joined) {
            let work = store.work_snapshot(project, task, 1).unwrap();
            assert_eq!(work.state, TaskState::Completed);
            assert_eq!(status(task), "answered");
        }
        let owed = store.owed_replies().unwrap();
        assert_eq!(owed.len(), 4);
        let reply = pending(teammate, lead, None, "Done.");
        assert!(store.insert_final_reply_message(&reply, &[own]).unwrap());
        assert!(!store.insert_final_reply_message(&reply, &[own]).unwrap());
        assert_eq!(store.owed_replies().unwrap().len(), 3);

        // Work passed on keeps its request waiting, and the answer resumes it.
        let asked = ask(teammate, lead, None);
        let run = admit(&asked);
        let passed_on = ask(lead, other, Some(asked.0));
        finish(run, lead, asked.0);
        assert_eq!(status(asked.0), "waiting");
        // A request waiting on others is underway, and stopping its seat ends it.
        let underway = |task: TaskId| {
            let work = store.project_active_work(project).unwrap().items;
            work.iter().any(|item| item.task == task)
        };
        assert!(underway(asked.0));
        let run = admit(&passed_on);
        finish(run, other, passed_on.0);
        let owed = store.owed_replies().unwrap();
        let answer = owed
            .iter()
            .find(|owed| owed.request == passed_on.0)
            .unwrap();
        assert_eq!(answer.resumes, Some((project, asked.0)));
        store
            .stop_pending_seat_work(project, Some(lead), &[])
            .unwrap();
        assert_eq!(status(asked.0), "stopped");
        assert!(!underway(asked.0));

        // Stopping queued work settles the request waiting on it.
        for stop_seat in [Some(other), None] {
            let asked = ask(teammate, lead, None);
            let run = admit(&asked);
            ask(lead, other, Some(asked.0));
            let said = Message::from_text(Role::Assistant, "Passed it on.");
            store
                .append_transcript(run, crate::AttemptId::FIRST, &said)
                .unwrap();
            finish(run, lead, asked.0);
            store
                .stop_pending_seat_work(project, stop_seat, &[])
                .unwrap();
            assert_eq!(
                status(asked.0),
                if stop_seat.is_some() {
                    "answered"
                } else {
                    "stopped"
                }
            );
            if stop_seat.is_none() {
                assert!(
                    store
                        .owed_replies()
                        .unwrap()
                        .iter()
                        .all(|owed| owed.request != asked.0),
                    "a team Stop must not promote the delegator's interim reply"
                );
            }
        }

        // The user's queued message does not hold a failed request.
        let asked = ask(teammate, lead, None);
        let run = admit(&asked);
        let mut typed = pending(lead, lead, Some((project, asked.0)), "Also this");
        typed.user_message = Some(Message::from_text(Role::User, "Also this"));
        store.insert_pending_message(&typed, None).unwrap();
        store
            .finish_run(run, RunState::Failed, lead, Some("boom"))
            .unwrap();
        assert_eq!(status(asked.0), "failed");

        // An interrupting correction keeps the request for the turn that resumes it.
        let asked = ask(teammate, lead, None);
        let run = admit(&asked);
        let correction = pending(lead, other, None, "Use the other bed");
        store
            .insert_interrupt_notice(&correction, project, None, run)
            .unwrap();
        store
            .finish_run(run, RunState::Cancelled, lead, None)
            .unwrap();
        assert_eq!(status(asked.0), "waiting");
        let notice = store
            .pending_messages(Some(project))
            .unwrap()
            .into_iter()
            .find(|pending| pending.id == correction.id)
            .unwrap();
        let resumed = RunId::new();
        store
            .admit_generate(
                &NewRun {
                    id: resumed,
                    target: RunTarget::Project {
                        project,
                        task: asked.0,
                    },
                    seat: lead,
                    route_id: "route".into(),
                    model: "model".into(),
                },
                crate::GenerateAdmissionOptions {
                    initial_user_turn: notice.user_message.as_ref(),
                    pending_message: Some(&notice),
                },
            )
            .unwrap();
        assert_eq!(status(asked.0), "working");
        finish(resumed, lead, asked.0);
        assert_eq!(status(asked.0), "answered");

        // Deleting a mission answers for its running work before the run stops, so the work
        // waiting on it hears why instead of answering with what it last said.
        let mission = hull_core::MissionId::new();
        store
            .create_mission(hull_core::CreateMissionInput {
                project,
                mission,
                name: "Mission".into(),
                goal: None,
                done_condition: None,
            })
            .unwrap();
        let asked = ask(teammate, lead, None);
        let run = admit(&asked);
        let passed_on = ask(lead, other, Some(asked.0));
        sql(
            &store,
            "UPDATE tasks SET mission_id=?1 WHERE id=?2",
            [mission.to_string(), passed_on.0.to_string()],
        );
        finish(run, lead, asked.0);
        let child = admit(&passed_on);
        store
            .answer_requests_into_mission(project, mission)
            .unwrap();
        store
            .finish_run(child, RunState::Cancelled, other, None)
            .unwrap();
        assert_eq!(status(asked.0), "waiting");
        assert!(store.owed_replies().unwrap().iter().any(|owed| {
            owed.request == passed_on.0 && owed.reply.contains("deleted the mission")
        }));
    }

    #[test]
    fn notice_rewound_within_a_run_is_delivered_on_next_admission() {
        let (_directory, store) = open_store();
        let seat = SeatId::HULL_LEAD;
        let first = RunId::new();
        let run = |id| NewRun {
            id,
            target: RunTarget::Host,
            seat,
            route_id: "route".into(),
            model: "model".into(),
        };
        store.begin_run(&run(first)).unwrap();
        let anchor = Message::from_text(Role::Assistant, "Earlier answer");
        store
            .append_transcript(first, crate::AttemptId::FIRST, &anchor)
            .unwrap();
        store
            .finish_run(first, RunState::Completed, seat, None)
            .unwrap();
        let notice = pending(seat, seat, None, "Remember this");
        assert_eq!(
            store.insert_notice(&notice, None, None, &[]).unwrap(),
            Some(first)
        );
        store.rewind_chat(None, seat, anchor.id()).unwrap();
        let next = RunId::new();
        let initial = Message::from_text(Role::User, "Continue");
        store
            .admit_generate(
                &run(next),
                crate::GenerateAdmissionOptions {
                    initial_user_turn: Some(&initial),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(
            store
                .transcripts_for_run(next)
                .unwrap()
                .iter()
                .filter(|entry| entry.message.id() == notice.id)
                .count(),
            1
        );
    }

    #[test]
    fn claiming_a_matching_message_records_it_once_in_the_running_request() {
        let (_directory, store) = open_store();
        let project = add_project(&store);
        let seat = add_seat(&store, project, "Seat");
        let sender = add_seat(&store, project, "Sender");
        let (task, delivery) = (TaskId::new(), TaskId::new());
        let message = pending(seat, sender, Some((project, delivery)), "follow up");
        let follow_up = Message::new(
            message.id,
            Role::User,
            vec![ContentBlock::Text {
                text: message.text.clone(),
            }],
        );
        for (task, input) in [
            (task, Message::from_text(Role::User, "start")),
            (delivery, follow_up),
        ] {
            store
                .create_task_with_input(crate::CreateTaskWithInput {
                    project,
                    task,
                    title: "Task".into(),
                    owner: seat,
                    input: vec![input],
                })
                .unwrap();
        }
        let run = begin_run(&store, RunTarget::Project { project, task }, seat);
        store.insert_pending_message(&message, None).unwrap();
        let claim = || {
            store
                .claim_waiting_messages(run, crate::AttemptId::FIRST)
                .unwrap()
        };
        // A final answer to an earlier turn's request joins this one too.
        sql(
            &store,
            "UPDATE tasks SET reply_message_id=?1 WHERE id=?2",
            params![message.id.to_string(), delivery.to_string()],
        );
        let has_waiting_messages = || store.has_waiting_messages(run).unwrap();
        assert!(has_waiting_messages());
        assert_eq!(claim()[0].id(), message.id);
        assert!(!has_waiting_messages());
        assert!(claim().is_empty());
        assert!(store.pending_messages(Some(project)).unwrap().is_empty());
        assert_eq!(
            store.transcripts_for_run(run).unwrap()[0].message.id(),
            message.id
        );
        assert_eq!(
            store
                .finish_run(run, hull_core::RunState::Cancelled, seat, None)
                .unwrap(),
            std::slice::from_ref(&message)
        );
        assert_eq!(store.pending_messages(Some(project)).unwrap(), [message]);
    }
}
