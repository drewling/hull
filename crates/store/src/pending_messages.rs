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
    /// A saved user message or already-framed notice. Other rows are framed on delivery.
    pub user_message: Option<Message>,
}

#[derive(Default)]
pub struct NextCallMessages {
    pub ready: std::collections::HashSet<MessageId>,
    pub steerable: std::collections::HashSet<MessageId>,
}

/// What a finished run's answer depends on; see [`Store::run_outcome`].
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RunOutcome {
    pub asked: bool,
    /// Why the seat withdrew, after the run ended, a question it asked.
    pub withdrawn: Option<String>,
    pub handed_off: bool,
    pub reply: Option<String>,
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

/// The first assignment in a revision chain with its mission and slice. Every revision names
/// that assignment, and only the seat that sent it can revise it.
fn revision_chain(
    transaction: &Transaction<'_>,
    revises: TaskId,
    project: ProjectId,
    requester: SeatId,
    recipient: SeatId,
) -> Result<
    (
        String,
        Option<hull_core::MissionId>,
        Option<hull_core::SliceId>,
    ),
    StoreError,
> {
    let (root, mission, slice) = transaction
        .query_row(
            "SELECT COALESCE(revision_root,id), mission_id, slice_id FROM tasks
              WHERE id=?1 AND project_id=?2 AND requester_seat=?3 AND owner=?4",
            params![
                revises.to_string(),
                project.to_string(),
                requester.to_string(),
                recipient.to_string()
            ],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, Option<String>>(1)?,
                    row.get::<_, Option<String>>(2)?,
                ))
            },
        )
        .optional()?
        .ok_or(StoreError::Work(crate::WorkErrorKind::RevisionNotFound))?;
    Ok((
        root,
        mission.as_deref().map(parse_id).transpose()?,
        slice.as_deref().map(parse_id).transpose()?,
    ))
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

/// Settles each of `requests` that is still unanswered with `reply`. Returns false when other
/// replies already settled all of them, so this one must not be delivered again.
fn settle_requests(
    transaction: &Transaction<'_>,
    reply: MessageId,
    requests: &[TaskId],
) -> Result<bool, StoreError> {
    let mut settled = requests.is_empty();
    for request in requests {
        if transaction.execute(
            "UPDATE tasks SET reply_message_id=?2 WHERE id=?1 AND reply_message_id IS NULL AND needs_no_answer=0",
            params![request.to_string(), reply.to_string()],
        )? > 0
        {
            crate::runs::close_ended_task(transaction, *request)?;
            settled = true;
        }
    }
    Ok(settled)
}

/// A message joining a running turn, noted as arriving mid-turn when it carries work.
fn steered_delivery(
    transaction: &Transaction<'_>,
    row: PendingMessage,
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

fn joins_running_turn(
    connection: &rusqlite::Connection,
    row: &PendingMessage,
    context: &crate::RunContext,
) -> Result<bool, StoreError> {
    if row.user_message.is_some()
        || row.work.is_none()
        || row
            .work
            .is_some_and(|(_, task)| Some(task) == context.task())
    {
        return Ok(true);
    }
    let Some((project, task)) = row.work else {
        return Ok(false);
    };
    connection
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM tasks queued JOIN tasks active ON active.id=?5
                 WHERE queued.id=?4 AND queued.project_id=?1 AND queued.revision_root IS NOT NULL
                   AND queued.revision_root=COALESCE(active.revision_root,active.id))
             OR EXISTS(SELECT 1 FROM tasks WHERE project_id=?1 AND reply_message_id=?2
         AND ((requester_seat=?3 AND EXISTS(SELECT 1 FROM runs source WHERE source.id=tasks.requester_run AND source.task_id=?5 AND source.seat_id=?3)) OR (id=?4 AND json_extract(input_json,'$[0].id')=?2)))",
            params![
                project.to_string(),
                row.id.to_string(),
                context.owner.to_string(),
                task.to_string(),
                context.task().map(|id| id.to_string())
            ],
            |row| row.get(0),
        )
        .map_err(Into::into)
}

/// While a turn answers the user, teammate messages wait for the next one. A notice starts no
/// turn, so it joins this one, as does what the answer depends on: a reply to a request this turn
/// sent, or a correction of its task, along with anything the same sender sent before it.
fn after_the_user(
    connection: &rusqlite::Connection,
    joining: Vec<PendingMessage>,
    context: &crate::RunContext,
) -> Result<Vec<PendingMessage>, StoreError> {
    // A wake's input and a summary are saved as unlabeled user messages too.
    let answers_user: bool = connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM transcripts WHERE run_id=?1 AND NOT rewound
             AND json_extract(message_json,'$.role')='user'
             AND json_extract(message_json,'$.sender_label') IS NULL
             AND json_extract(message_json,'$.covered_up_to') IS NULL)
         AND NOT EXISTS(SELECT 1 FROM wake_intents WHERE delivered_run_id=?1)",
        [context.run.to_string()],
        |row| row.get(0),
    )?;
    if !answers_user {
        return Ok(joining);
    }
    let mut needed_through = std::collections::HashMap::new();
    for (index, row) in joining.iter().enumerate() {
        let task = row
            .work
            .map(|(_, task)| task)
            .filter(|task| Some(*task) != context.task());
        let needed: bool = connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM tasks WHERE (reply_message_id=?1 AND requester_run=?2)
                 OR (id=?3 AND revision_root IS NOT NULL))",
            params![
                row.id.to_string(),
                context.run.to_string(),
                task.map(|task| task.to_string())
            ],
            |row| row.get(0),
        )?;
        if needed {
            needed_through.insert(row.from_seat, index);
        }
    }
    Ok(joining
        .into_iter()
        .enumerate()
        .filter(|(index, row)| {
            row.from_seat == context.owner
                // Only a notice from a teammate arrives already framed.
                || row.user_message.is_some()
                || needed_through
                    .get(&row.from_seat)
                    .is_some_and(|last| index <= last)
        })
        .map(|(_, row)| row)
        .collect())
}

fn steerable_one_way_task(
    connection: &Connection,
    project: ProjectId,
    active_task: TaskId,
    owner: SeatId,
    message: MessageId,
) -> Result<Option<TaskId>, StoreError> {
    connection
        .query_row(
            "SELECT queued.id FROM tasks AS queued
             JOIN tasks AS active ON active.id=?1
             JOIN pending_messages AS pending ON pending.task_id=queued.id
             WHERE queued.project_id=?2 AND queued.owner=?3
               AND pending.id=?4 AND pending.seat_id=?3 AND pending.claimed_run IS NULL
               AND pending.message_json IS NULL AND pending.from_seat=queued.requester_seat
               AND active.project_id=?2 AND active.owner=?3
               AND queued.id<>active.id AND queued.state='pending' AND active.state='pending'
               AND queued.revision_root IS NULL AND queued.needs_no_answer=1
               AND queued.reply_message_id IS NULL AND queued.requester_seat IS NOT NULL
               AND queued.requester_seat IS active.requester_seat
               AND queued.mission_id IS active.mission_id AND queued.slice_id IS active.slice_id",
            params![
                active_task.to_string(),
                project.to_string(),
                owner.to_string(),
                message.to_string()
            ],
            |row| row.get::<_, String>(0),
        )
        .optional()?
        .as_deref()
        .map(parse_id)
        .transpose()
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
            let pending = Self::read_pending(&transaction, Some(project), None, None, false)?
                .into_iter()
                .find(|pending| pending.id == message)
                .ok_or(StoreError::Run(crate::RunErrorKind::InvalidTransition))?;
            let continuation: bool = transaction.query_row(
                "SELECT EXISTS(SELECT 1 FROM pending_messages pending
                 JOIN tasks request ON request.reply_message_id=pending.id
                 JOIN runs source ON source.id=request.requester_run
                 WHERE pending.id=?1 AND pending.seat_id=request.requester_seat
                   AND source.seat_id=pending.seat_id AND source.project_id=?2
                   AND source.task_id=pending.task_id)",
                params![message.to_string(), project.to_string()],
                |row| row.get(0),
            )?;
            if !continuation {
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

    /// Finds the requester's still-live task to resume when an answer returns.
    ///
    /// A stopped request never resumes because its task and source run must both remain live.
    pub fn reply_continuation_task(
        &self,
        request: TaskId,
        requester: SeatId,
    ) -> Result<Option<(ProjectId, TaskId)>, StoreError> {
        self.with_connection(|connection| {
            let row: Option<(String, String)> = connection
                .query_row(
                    "SELECT run.project_id,run.task_id
                     FROM tasks request JOIN runs run ON run.id=request.requester_run
                     JOIN tasks task ON task.id=run.task_id
                     WHERE request.id=?1 AND request.requester_seat=?2
                       AND run.seat_id=?2 AND run.project_id IS NOT NULL AND run.task_id IS NOT NULL
                       AND run.state NOT IN ('cancelled','interrupted')
                       AND task.owner=?2 AND task.state<>'cancelled'",
                    params![request.to_string(), requester.to_string()],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?;
            row.map(|(project, task)| Ok((parse_id(&project)?, parse_id(&task)?)))
                .transpose()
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
            if !settle_requests(&transaction, message.id, settles)? {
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
                     AND claimed_run IS NULL AND message_json IS NOT NULL AND is_notice=0 RETURNING message_json",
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

    /// Links an unread, one-way assignment to the recipient's active work so its normal next-call
    /// claim can deliver it. The caller selected the message explicitly; unrelated work remains queued.
    ///
    /// # Errors
    /// Returns an error if the active run cannot be read or the link cannot be saved.
    pub fn steer_queued_one_way_message(
        &self,
        run: RunId,
        message: MessageId,
    ) -> Result<bool, StoreError> {
        self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let record = crate::runs::load_run(&transaction, run)?;
            let (Some(project), Some(active_task)) = (record.context.project(), record.context.task()) else {
                return Ok(false);
            };
            if record.state != RunState::Running {
                return Ok(false);
            }
            let Some(queued) = steerable_one_way_task(
                &transaction,
                project,
                active_task,
                record.context.owner,
                message,
            )? else { return Ok(false) };
            let changed = transaction.execute(
                "UPDATE tasks SET revision_root=(SELECT COALESCE(revision_root,id) FROM tasks WHERE id=?2)
                 WHERE id=?1 AND revision_root IS NULL",
                params![queued.to_string(), active_task.to_string()],
            )?;
            transaction.commit()?;
            Ok(changed == 1)
        })
    }

    /// Messages the seat's current turn can claim, for queue labels and shell waits.
    ///
    /// # Errors
    /// Returns an error when the running turn or its messages cannot be read.
    pub fn next_call_messages(
        &self,
        project: Option<ProjectId>,
        seat: SeatId,
    ) -> Result<Option<(RunId, NextCallMessages)>, StoreError> {
        self.with_connection(|connection| {
            let run: Option<String> = connection
                .query_row(
                    "SELECT id FROM runs WHERE project_id IS ?1 AND seat_id=?2 AND state='running'",
                    params![project.map(|id| id.to_string()), seat.to_string()],
                    |row| row.get(0),
                )
                .optional()?;
            let Some(run) = run else { return Ok(None) };
            let context = crate::runs::load_run(connection, parse_id(&run)?)?.context;
            let pending = Self::read_pending(
                connection,
                context.project(),
                Some(context.owner),
                None,
                false,
            )?;
            let waiting = Self::waiting_messages(connection, &context)?
                .into_iter()
                .map(|row| row.id)
                .collect();
            let steerable = match (context.project(), context.task()) {
                (Some(project), Some(task)) => pending
                    .iter()
                    .filter_map(|row| {
                        steerable_one_way_task(connection, project, task, context.owner, row.id)
                            .map(|eligible| eligible.map(|_| row.id))
                            .transpose()
                    })
                    .collect::<Result<_, StoreError>>()?,
                _ => Default::default(),
            };
            Ok(Some((
                context.run,
                NextCallMessages {
                    ready: waiting,
                    steerable,
                },
            )))
        })
    }

    fn waiting_messages(
        connection: &rusqlite::Connection,
        context: &crate::RunContext,
    ) -> Result<Vec<PendingMessage>, StoreError> {
        let pending = Self::read_pending(
            connection,
            context.project(),
            Some(context.owner),
            None,
            false,
        )?;
        let joining = pending
            .into_iter()
            .filter_map(|row| {
                joins_running_turn(connection, &row, context)
                    .map(|joins| joins.then_some(row))
                    .transpose()
            })
            .collect::<Result<Vec<_>, StoreError>>()?;
        after_the_user(connection, joining, context)
    }

    /// Attaches notices and final answers for this work to a running seat, including delivery that
    /// supersedes a finished draft. A fresh request stays queued for its own turn so its work and
    /// outcome keep the request's task, and a finished answer is not discarded for it.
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
            let mut claimed = Vec::with_capacity(pending.len());
            for mut row in pending {
                let message = match row.user_message.take() {
                    Some(notice) => notice,
                    None => steered_delivery(&transaction, row)?,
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
        self.insert_pending_message_inner(message, work, None, &[], false, None)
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
        needs_no_answer: bool,
        revises: Option<TaskId>,
    ) -> Result<(), StoreError> {
        self.insert_pending_message_inner(
            message,
            work,
            Some(authority),
            &[],
            needs_no_answer,
            revises,
        )
        .map(|_| ())
    }

    /// Records the one automatic reply which settles `requests`, together with its delivery.
    /// Returns false when other completed branches already settled all of them.
    pub fn insert_final_reply_message(
        &self,
        message: &PendingMessage,
        work: Option<(&CreateWorkInput, Option<TaskId>)>,
        requests: &[TaskId],
    ) -> Result<bool, StoreError> {
        self.insert_pending_message_inner(message, work, None, requests, true, None)
    }

    fn insert_pending_message_inner(
        &self,
        message: &PendingMessage,
        work: Option<(&CreateWorkInput, Option<TaskId>)>,
        authority: Option<(RunId, Option<&str>)>,
        settles: &[TaskId],
        needs_no_answer: bool,
        revises: Option<TaskId>,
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
            if !settle_requests(&transaction, message.id, settles)? {
                return Ok(false);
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
                let revision = revises
                    .map(|revises| {
                        revision_chain(
                            &transaction,
                            revises,
                            work.scope.project(),
                            message.from_seat,
                            message.seat,
                        )
                    })
                    .transpose()?;
                let mut work = std::borrow::Cow::Borrowed(work);
                let revision_root = if let Some((root, mission, slice)) = revision {
                    if work.scope.mission().is_some_and(|id| Some(id) != mission)
                        || work.scope.slice().is_some_and(|id| Some(id) != slice)
                    {
                        return Err(StoreError::Work(crate::WorkErrorKind::RevisionScope));
                    }
                    work.to_mut().scope =
                        hull_core::Scope::new(work.scope.project(), mission, slice).map_err(
                            |_| StoreError::Work(crate::WorkErrorKind::InvalidExecutionInput),
                        )?;
                    Some(root)
                } else {
                    None
                };
                // A Hull-chat run has no source task. Its first persisted user turn is the
                // durable authority for an explicit user request sent to a project lead.
                // Other host activity (wakes, notices, and agent messages) has no such turn.
                let delivery_requested = match authority {
                    Some((run, _)) => run_has_direct_user_turn(&transaction, run)?,
                    None => false,
                } || match origin {
                    Some(task) => task_delivery_requested(&transaction, task)?,
                    None => false,
                };
                persist_create_work(&transaction, &work, delivery_requested)?;
                transaction.execute(
                    "UPDATE tasks SET requester_seat=?2,requester_run=?3,origin_task=?4,
                     revision_root=?5,needs_no_answer=?6 WHERE id=?1",
                    params![
                        work.task.to_string(),
                        message.from_seat.to_string(),
                        authority.map(|(run, _)| run.to_string()),
                        origin.map(|task| task.to_string()),
                        revision_root,
                        needs_no_answer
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
            let seats = "SELECT id FROM seats WHERE project_id=?1 AND (?2 IS NULL OR id=?2)";
            let arguments = params![
                project.to_string(),
                seat.map(|seat| seat.to_string()),
                serde_json::to_string(stopped_tasks)?,
            ];
            // A composer follow-up or a prior stop pass can share the active task. The run must end first.
            transaction.execute(
                &format!("UPDATE tasks SET state='cancelled', revision=revision+1
                    WHERE project_id=?1 AND state='pending' AND id IN (
                        SELECT task_id FROM pending_messages WHERE seat_id IN ({seats})
                        UNION SELECT value FROM json_each(?3)
                    )
                    AND NOT EXISTS (SELECT 1 FROM runs WHERE task_id=tasks.id AND state='running')"),
                arguments,
            )?;
            let messages = transaction.execute(
                &format!("DELETE FROM pending_messages WHERE is_notice=0 AND seat_id IN ({seats})"),
                &arguments[..2],
            )?;
            let wakes = transaction.execute(
                &format!("UPDATE wake_intents SET last_failure='cancelled', stop_reason='cancelled', revision=revision+1 WHERE project_id=?1 AND state='pending' AND stop_reason IS NULL AND target_seat IN ({seats})"),
                &arguments[..2],
            )?;
            transaction.commit()?;
            Ok(messages + wakes)
        })
    }

    /// The message request `owner` owes an answer to when `task` finishes: the request `task`
    /// serves when `owner` owns that request, so a result coming back continues it, or else `task`
    /// itself when `owner` owns it. Returns the request's task, its requester and its text.
    ///
    /// # Errors
    /// Returns an error if the read fails or a stored ID is malformed.
    pub fn open_request(
        &self,
        task: TaskId,
        owner: SeatId,
    ) -> Result<Option<(TaskId, SeatId, String)>, StoreError> {
        self.with_connection(|connection| {
            let row: Option<(String, String, String)> = connection
                .query_row(
                    "SELECT request.id,request.requester_seat,request.outcome
                     FROM tasks task LEFT JOIN tasks origin ON origin.id=task.origin_task
                     JOIN tasks request ON request.id=CASE
                         WHEN origin.owner=?2 THEN origin.id WHEN task.owner=?2 THEN task.id END
                     WHERE task.id=?1 AND request.requester_seat IS NOT NULL
                         AND request.reply_message_id IS NULL AND request.needs_no_answer=0
                         AND request.outcome IS NOT NULL",
                    params![task.to_string(), owner.to_string()],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                )
                .optional()?;
            row.map(|(task, requester, text)| Ok((parse_id(&task)?, parse_id(&requester)?, text)))
                .transpose()
        })
    }

    /// The requests a running turn owes an answer to: the one its own task serves, then those that
    /// joined it.
    ///
    /// # Errors
    /// Returns an error if the read fails or a stored ID is malformed.
    pub fn open_requests(
        &self,
        run: RunId,
        owner: SeatId,
    ) -> Result<Vec<(TaskId, SeatId, String)>, StoreError> {
        let own = self.with_connection(|connection| {
            Ok(crate::runs::load_run(connection, run)?.context.task())
        })?;
        let mut requests = Vec::new();
        for task in own.into_iter().chain(self.joined_tasks(run)?) {
            requests.extend(self.open_request(task, owner)?);
        }
        requests.retain(|(_, requester, _)| *requester != owner);
        Ok(requests)
    }

    /// The tasks of the messages that joined this running turn.
    ///
    /// # Errors
    /// Returns an error if the read fails or a stored ID is malformed.
    pub fn joined_tasks(&self, run: RunId) -> Result<Vec<TaskId>, StoreError> {
        self.with_connection(|connection| {
            let mut statement = connection.prepare(
                "SELECT task_id FROM pending_messages WHERE claimed_run=?1 AND task_id IS NOT NULL
                 ORDER BY created_at,rowid",
            )?;
            let rows = statement.query_map([run.to_string()], |row| row.get::<_, String>(0))?;
            rows.map(|row| parse_id(&row?)).collect()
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
    /// does with it, nor did one join `run`, so a turn that has nothing to add finishes it.
    ///
    /// # Errors
    /// Returns an error if the read fails or a stored ID is malformed.
    pub fn reply_needs_no_answer(
        &self,
        run: RunId,
        task: TaskId,
        owner: SeatId,
    ) -> Result<bool, StoreError> {
        if self.open_request(task, owner)?.is_some() || !self.open_requests(run, owner)?.is_empty()
        {
            return Ok(false);
        }
        self.with_connection(|connection| {
            Ok(connection.query_row(
                "SELECT EXISTS(SELECT 1 FROM tasks WHERE id=?1 AND owner=?2
                     AND requester_seat IS NOT NULL
                     AND (reply_message_id IS NOT NULL OR needs_no_answer=1))",
                params![task.to_string(), owner.to_string()],
                |row| row.get(0),
            )?)
        })
    }

    /// Reads the source work's completion state once for both an empty-response reminder and
    /// final persistence.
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
        if !self.work_needs_completion(project, task, owner)? {
            return Ok(RunWorkCompletion::NotNeeded);
        }
        let source = match self.run_source_task(run, attempt, owner) {
            Ok(source) => source,
            Err(StoreError::Work(crate::WorkErrorKind::WrongOwner)) => {
                return Ok(RunWorkCompletion::NotNeeded);
            }
            Err(error) => return Err(error),
        };
        if source != Some(task) {
            return Ok(RunWorkCompletion::NotNeeded);
        }
        Ok(if self.reply_needs_no_answer(run, task, owner)? {
            RunWorkCompletion::Ready
        } else {
            RunWorkCompletion::AnswerNeeded
        })
    }

    /// What `run`'s answer to `request` depends on, read without its transcript: whether it asked
    /// the user a question that was not withdrawn, the reason it later withdrew one, whether it handed work to another seat whose reply had not
    /// reached it, so a later turn answers, and its final reply, or else the result it declared for `task`.
    /// A message the seat sent itself, such as a command's result, counts while it is pending,
    /// unless it is `run`'s own task.
    ///
    /// # Errors
    /// Returns an error if the read fails.
    pub fn run_outcome(
        &self,
        run: RunId,
        task: TaskId,
        request: TaskId,
    ) -> Result<RunOutcome, StoreError> {
        self.with_connection(|connection| {
            let (asked, withdrawn, handed_off, reply) = connection.query_row(
                "SELECT EXISTS(SELECT 1 FROM decisions WHERE source_run_id=?1 AND state<>'cancelled'),
                    (SELECT json_extract(summary_json,'$.reason') FROM activity
                        JOIN decisions ON decision_id=ref_id JOIN runs ON runs.id=source_run_id
                        WHERE runs.id=?1 AND kind='decision_cancelled' AND at>=ended_at
                        ORDER BY activity.id DESC LIMIT 1),
                    EXISTS(SELECT 1 FROM tasks sent
                        JOIN tasks request ON request.id=?3 JOIN runs run ON run.id=?1
                        WHERE sent.origin_task=request.id AND sent.requester_seat=run.seat_id AND sent.needs_no_answer=0
                            AND sent.owner<>request.requester_seat
                            AND (sent.owner<>run.seat_id OR (sent.state='pending' AND sent.id<>run.task_id))
                            AND (sent.state<>'cancelled' OR sent.reply_message_id IS NOT NULL)
                            AND (sent.reply_message_id IS NULL OR EXISTS(
                                SELECT 1 FROM pending_messages WHERE id=sent.reply_message_id)
                                OR EXISTS(SELECT 1 FROM transcripts JOIN runs later ON later.id=run_id
                                    WHERE message_id=sent.reply_message_id AND later.rowid>run.rowid))),
                    COALESCE((SELECT text FROM run_final_replies WHERE run_id=?1),
                        (SELECT outcome_result FROM tasks WHERE id=?2))",
                params![run.to_string(), task.to_string(), request.to_string()],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )?;
            Ok(RunOutcome {
                asked,
                withdrawn,
                handed_off,
                reply,
            })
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

    /// The seat's latest finished run on each request nobody has answered yet, as the run, its
    /// project and task, and the seat that owes the answer. A request whose requester is its own
    /// seat, or that is itself a reply, never gets an automatic answer. Finishing
    /// a run and saving its answer are separate writes, so a restart between them leaves one here.
    /// Same request rules as [`Store::open_request`].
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
                 LEFT JOIN tasks origin ON origin.id=task.origin_task
                 JOIN tasks request ON request.id=CASE
                     WHEN origin.owner=run.seat_id THEN origin.id WHEN task.owner=run.seat_id THEN task.id END
                 WHERE run.state IN ('completed','failed') AND run.rewound=0
                     AND run.rowid=(SELECT latest.rowid FROM runs latest WHERE latest.task_id=run.task_id
                         AND latest.seat_id=run.seat_id ORDER BY latest.started_at DESC, latest.rowid DESC LIMIT 1)
                     AND request.requester_seat IS NOT NULL AND request.requester_seat<>run.seat_id
                     AND request.reply_message_id IS NULL AND request.needs_no_answer=0 AND request.outcome IS NOT NULL
                 UNION ALL
                 -- A message that joined a turn has no run of its own. Only the seat's latest turn can
                 -- have stopped between finishing and answering, so older ones are never answered late.
                 SELECT run.id,run.project_id,joined.id,run.seat_id
                 FROM runs run JOIN transcripts ON transcripts.run_id=run.id
                 JOIN tasks joined ON joined.owner=run.seat_id
                     AND json_extract(joined.input_json,'$[0].id')=message_id
                 LEFT JOIN tasks origin ON origin.id=joined.origin_task
                 JOIN tasks request ON request.id=CASE
                     WHEN origin.owner=run.seat_id THEN origin.id ELSE joined.id END
                 WHERE run.state='completed' AND run.rewound=0 AND joined.state='completed'
                     AND run.rowid=(SELECT MAX(rowid) FROM runs WHERE seat_id=run.seat_id)
                     AND request.requester_seat<>run.seat_id
                     AND request.reply_message_id IS NULL AND request.needs_no_answer=0 AND request.outcome IS NOT NULL
                     AND NOT EXISTS(SELECT 1 FROM runs WHERE task_id=joined.id)",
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
        self.with_connection(|connection| {
            Self::read_pending(connection, project, None, None, false)
        })
    }

    pub(crate) fn read_pending(
        connection: &rusqlite::Connection,
        project: Option<ProjectId>,
        waiting_for: Option<SeatId>,
        claimed_run: Option<RunId>,
        only_question_requests: bool,
    ) -> Result<Vec<PendingMessage>, StoreError> {
        let mut statement = connection.prepare(
                "SELECT pending_messages.id, pending_messages.seat_id, pending_messages.task_id, pending_messages.from_seat, pending_messages.text, pending_messages.display_text, pending_messages.created_at, pending_messages.message_json
                 FROM pending_messages JOIN seats ON seats.id = pending_messages.seat_id
                 WHERE seats.project_id IS ?1 AND claimed_run IS ?3 AND (is_notice=0 OR (?2 IS NOT NULL AND task_id IS NULL) OR (?2 IS NULL AND task_id IS NOT NULL))
                 AND (NOT ?4 OR (pending_messages.task_id IS NOT NULL
                    AND EXISTS(SELECT 1 FROM decisions WHERE source_run_id=?3)))
                 AND NOT (seats.project_id IS NULL AND pending_messages.task_id IS NOT NULL)
                 -- A seat's own wakes and Hull's triage keep their own turn and its checks.
                 AND (?2 IS NULL OR (pending_messages.seat_id=?2 AND ((is_notice=1 AND task_id IS NULL) OR (message_json IS NULL
                    AND pending_messages.from_seat<>?2))))
                 ORDER BY pending_messages.created_at, pending_messages.rowid",
            )?;
        let rows = statement.query_map(
            params![
                project.map(|id| id.to_string()),
                waiting_for.map(|seat| seat.to_string()),
                claimed_run.map(|run| run.to_string()),
                only_question_requests,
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

fn task_delivery_requested(
    transaction: &Transaction<'_>,
    task: TaskId,
) -> Result<bool, StoreError> {
    transaction
        .query_row(
            "SELECT delivery_requested FROM tasks WHERE id=?1",
            [task.to_string()],
            |row| row.get(0),
        )
        .map_err(StoreError::from)
}

/// Whether a host run was started from a direct user turn, rather than a wake or a teammate
/// message. Wakes can persist synthetic user context, so they are excluded by durable wake
/// admission; a direct initial turn is persisted at sequence one.
fn run_has_direct_user_turn(transaction: &Transaction<'_>, run: RunId) -> Result<bool, StoreError> {
    let message: Option<String> = transaction
        .query_row(
            "SELECT transcript.message_json
             FROM runs
             JOIN transcripts transcript ON transcript.run_id=runs.id
             WHERE runs.id=?1 AND runs.project_id IS NULL
               AND transcript.sequence=1 AND transcript.attempt=1 AND NOT transcript.rewound
               AND NOT EXISTS(SELECT 1 FROM wake_intents wake
                              WHERE wake.delivered_run_id=runs.id)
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
    use crate::NewRun;
    use hull_core::{RunTarget, SeatId, TaskId, TaskState};

    use tempfile::TempDir;

    fn open_store() -> (TempDir, Store) {
        let directory = TempDir::new().unwrap();
        let store = Store::open(directory.path().join("store.sqlite")).unwrap();
        (directory, store)
    }

    #[test]
    fn one_way_work_needs_no_answer_without_settling_itself() {
        let (_directory, store) = open_store();
        let project = ProjectId::new();
        let recipient = SeatId::new();
        let task = TaskId::new();
        let run = RunId::new();
        store
            .create_project(project, "Project", std::path::Path::new("/project"))
            .unwrap();
        store
            .create_seat(project, recipient, "Worker", "role")
            .unwrap();
        store
            .begin_run(&NewRun {
                id: run,
                target: RunTarget::Host,
                seat: SeatId::HULL_LEAD,
                route_id: "route".into(),
                model: "model".into(),
            })
            .unwrap();
        let pending = PendingMessage {
            id: MessageId::new(),
            seat: recipient,
            work: Some((project, task)),
            from_seat: SeatId::HULL_LEAD,
            text: "Do the work".into(),
            display_text: None,
            created_at: Timestamp::now(),
            user_message: None,
        };
        let (text, label) = store
            .with_connection(|connection| framed_pending_text(&connection.transaction()?, &pending))
            .unwrap();
        let input = Message::new(pending.id, Role::User, vec![ContentBlock::Text { text }])
            .with_sender_label(label);
        let work = CreateWorkInput {
            task,
            scope: hull_core::Scope::of_project(project),
            title: "Work".into(),
            outcome: pending.text.clone(),
            done_condition: Some("Done".into()),
            owner: recipient,
            input: vec![input],
        };
        store
            .insert_pending_message_for_run(&pending, Some((&work, None)), (run, None), true, None)
            .unwrap();
        assert!(store.open_request(task, recipient).unwrap().is_none());
        store
            .with_connection(|connection| {
                let (no_answer, reply): (bool, Option<String>) = connection.query_row(
                    "SELECT needs_no_answer,reply_message_id FROM tasks WHERE id=?1",
                    [task.to_string()],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )?;
                assert!(no_answer);
                assert!(reply.is_none());
                Ok(())
            })
            .unwrap();
    }

    #[test]
    fn host_user_message_marks_only_its_delegated_project_work_for_delivery() {
        let (_directory, store) = open_store();
        let project = ProjectId::new();
        let recipient = SeatId::new();
        store
            .create_project(project, "Project", std::path::Path::new("/project"))
            .unwrap();
        store
            .create_seat(project, recipient, "Lead", "lead")
            .unwrap();

        let user_run = RunId::new();
        let user_turn = Message::from_text(Role::User, "Ask the project lead for a weekly report.");
        store
            .admit_generate(
                &NewRun {
                    id: user_run,
                    target: RunTarget::Host,
                    seat: SeatId::HULL_LEAD,
                    route_id: "route".into(),
                    model: "model".into(),
                },
                crate::GenerateAdmissionOptions {
                    initial_user_turn: Some(&user_turn),
                    ..Default::default()
                },
            )
            .unwrap();

        let delegated = TaskId::new();
        let pending = PendingMessage {
            id: MessageId::new(),
            seat: recipient,
            work: Some((project, delegated)),
            from_seat: SeatId::HULL_LEAD,
            text: "Create the requested report routine.".into(),
            display_text: None,
            created_at: Timestamp::now(),
            user_message: None,
        };
        let (text, label) = store
            .with_connection(|connection| framed_pending_text(&connection.transaction()?, &pending))
            .unwrap();
        let input = Message::new(pending.id, Role::User, vec![ContentBlock::Text { text }])
            .with_sender_label(label);
        let work = CreateWorkInput {
            task: delegated,
            scope: hull_core::Scope::of_project(project),
            title: "Requested report".into(),
            outcome: pending.text.clone(),
            done_condition: Some("Done".into()),
            owner: recipient,
            input: vec![input],
        };
        store
            .insert_pending_message_for_run(
                &pending,
                Some((&work, None)),
                (user_run, None),
                false,
                None,
            )
            .unwrap();
        store
            .reserve_shell_completion_wake(None, None, SeatId::HULL_LEAD, user_run, "build")
            .unwrap();
        store
            .finish_run(user_run, RunState::Completed, SeatId::HULL_LEAD, None)
            .unwrap();

        // A shell completion wakes Hull with a user-role continuation that is not the user.
        let context = r#"{"kind":"shell_completion","results":[]}"#;
        store
            .create_shell_completion_wake_batch(
                None,
                SeatId::HULL_LEAD,
                user_run,
                &["build".into()],
                context,
            )
            .unwrap();
        let wake = store
            .pending_host_wakes_due_page(Timestamp::now(), None, 10)
            .unwrap()
            .wakes[0]
            .id;
        let wake_run = RunId::new();
        let wake_turn = Message::from_text(Role::User, "Background command finished.");
        store
            .admit_generate(
                &NewRun {
                    id: wake_run,
                    target: RunTarget::Host,
                    seat: SeatId::HULL_LEAD,
                    route_id: "route".into(),
                    model: "model".into(),
                },
                crate::GenerateAdmissionOptions {
                    initial_user_turn: Some(&wake_turn),
                    wake: Some((wake, Some(context))),
                    ..Default::default()
                },
            )
            .unwrap();
        let internal = TaskId::new();
        let internal_pending = PendingMessage {
            id: MessageId::new(),
            seat: recipient,
            work: Some((project, internal)),
            from_seat: SeatId::HULL_LEAD,
            text: "Perform internal housekeeping.".into(),
            display_text: None,
            created_at: Timestamp::now(),
            user_message: None,
        };
        let (text, label) = store
            .with_connection(|connection| {
                framed_pending_text(&connection.transaction()?, &internal_pending)
            })
            .unwrap();
        let internal_work = CreateWorkInput {
            task: internal,
            scope: hull_core::Scope::of_project(project),
            title: "Housekeeping".into(),
            outcome: internal_pending.text.clone(),
            done_condition: Some("Done".into()),
            owner: recipient,
            input: vec![
                Message::new(
                    internal_pending.id,
                    Role::User,
                    vec![ContentBlock::Text { text }],
                )
                .with_sender_label(label),
            ],
        };
        store
            .insert_pending_message_for_run(
                &internal_pending,
                Some((&internal_work, None)),
                (wake_run, None),
                false,
                None,
            )
            .unwrap();

        store
            .with_connection(|connection| {
                let rows = [delegated, internal]
                    .into_iter()
                    .map(|task| {
                        connection.query_row(
                            "SELECT delivery_requested,requester_run FROM tasks WHERE id=?1",
                            [task.to_string()],
                            |row| Ok((row.get::<_, bool>(0)?, row.get::<_, Option<String>>(1)?)),
                        )
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                assert_eq!(rows[0], (true, Some(user_run.to_string())));
                assert_eq!(rows[1], (false, Some(wake_run.to_string())));
                Ok(())
            })
            .unwrap();
    }

    #[test]
    fn notice_is_queued_or_appended_without_work() {
        let (directory, store) = open_store();
        let project = ProjectId::new();
        let sender = SeatId::new();
        let recipient = SeatId::new();
        store
            .create_project(project, "Project", std::path::Path::new("/project"))
            .unwrap();
        store
            .create_seat(project, sender, "Sender", "role")
            .unwrap();
        store
            .create_seat(project, recipient, "Recipient", "role")
            .unwrap();
        let run = RunId::new();
        store
            .begin_run(&NewRun {
                id: run,
                target: RunTarget::Host,
                seat: SeatId::HULL_LEAD,
                route_id: "route".into(),
                model: "model".into(),
            })
            .unwrap();
        let notice = PendingMessage {
            id: MessageId::new(),
            seat: recipient,
            work: None,
            from_seat: SeatId::HULL_LEAD,
            text: "update".into(),
            display_text: None,
            created_at: Timestamp::now(),
            user_message: None,
        };
        assert_eq!(
            store
                .insert_notice(&notice, Some(project), Some((run, None)), &[])
                .unwrap(),
            None
        );
        assert!(store.pending_messages(Some(project)).unwrap().is_empty());
        drop(store);
        let store = Store::open(directory.path().join("store.sqlite")).unwrap();
        store
            .with_connection(|connection| {
                let count: i64 = connection.query_row(
                    "SELECT count(*) FROM pending_messages WHERE id=?1 AND is_notice=1",
                    [notice.id.to_string()],
                    |row| row.get(0),
                )?;
                assert_eq!(count, 1);
                Ok(())
            })
            .unwrap();
        let task = TaskId::new();
        let pending = PendingMessage {
            id: MessageId::new(),
            seat: recipient,
            work: Some((project, task)),
            from_seat: sender,
            text: "start work".into(),
            display_text: None,
            created_at: Timestamp::now(),
            user_message: None,
        };
        let (text, label) = store
            .with_connection(|connection| framed_pending_text(&connection.transaction()?, &pending))
            .unwrap();
        let initial = Message::new(pending.id, Role::User, vec![ContentBlock::Text { text }])
            .with_sender_label(label);
        let work = CreateWorkInput {
            task,
            scope: hull_core::Scope::of_project(project),
            title: "Work".into(),
            outcome: "Finish".into(),
            done_condition: Some("Done".into()),
            owner: recipient,
            input: vec![initial.clone()],
        };
        store
            .insert_pending_message(&pending, Some((&work, None)))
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
                    pending_message: Some(&pending),
                    ..Default::default()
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
        let store = Store::open(directory.path().join("store.sqlite")).unwrap();
        assert_eq!(store.transcripts_for_run(admitted.id).unwrap().len(), 3);
        assert_eq!(
            store.pending_messages(Some(project)).unwrap()[0].id,
            urgent.id
        );
        let run = RunId::new();
        store
            .begin_run(&NewRun {
                id: run,
                target: RunTarget::Host,
                seat: SeatId::HULL_LEAD,
                route_id: "route".into(),
                model: "model".into(),
            })
            .unwrap();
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
            let input = Message::from_text(Role::User, "check");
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
                    .insert_final_reply_message(&replies[i], None, &[tasks[i]])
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
                .insert_final_reply_message(&replies[2], None, &[tasks[2]])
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

    /// Fresh requests from the same teammate wait for their own task turns, even while a chat for
    /// that teammate is running.
    #[test]
    fn fresh_requests_from_the_same_teammate_keep_their_own_turns() {
        let (_directory, store) = open_store();
        let project = ProjectId::new();
        let [lead, teammate] = [SeatId::new(), SeatId::new()];
        store
            .create_project(project, "Project", std::path::Path::new("/project"))
            .unwrap();
        for (seat, name) in [(lead, "Lead"), (teammate, "Teammate")] {
            store.create_seat(project, seat, name, "role").unwrap();
        }
        let ask = |from: SeatId, to: SeatId| {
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
                done_condition: Some("Done".into()),
                owner: to,
                input: vec![
                    Message::new(pending.id, Role::User, vec![ContentBlock::Text { text }])
                        .with_sender_label(label),
                ],
            };
            store
                .insert_pending_message_inner(&pending, Some((&work, None)), None, &[], false, None)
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
        let finish = |run, state| store.finish_run(run, state, lead, None).unwrap();
        let chat = || {
            let task = TaskId::new();
            store
                .create_task_with_input(crate::CreateTaskWithInput {
                    project,
                    task,
                    title: "Chat".into(),
                    owner: lead,
                    input: vec![Message::from_text(Role::User, "start")],
                })
                .unwrap();
            start(task)
        };

        let first = chat();
        store.with_connection(|connection| {
            connection.execute("UPDATE tasks SET requester_seat=?2 WHERE id=(SELECT task_id FROM runs WHERE id=?1)", params![first.to_string(), teammate.to_string()])?;
            Ok(())
        }).unwrap();
        let from_teammate = ask(teammate, lead);
        let second_request = ask(teammate, lead);
        assert!(claim(first).is_empty());
        assert!(store.joined_tasks(first).unwrap().is_empty());
        finish(first, RunState::Completed);
        for task in [from_teammate, second_request] {
            let run = start(task);
            assert_eq!(claim(run).len(), 1);
            assert_eq!(store.joined_tasks(run).unwrap(), [task]);
            finish(run, RunState::Completed);
        }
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
        let notice = PendingMessage {
            id: MessageId::new(),
            seat,
            work: None,
            from_seat: seat,
            text: "Remember this".into(),
            display_text: None,
            created_at: Timestamp::now(),
            user_message: None,
        };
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
    fn waiting_messages_match_what_the_active_run_can_claim() {
        let (_directory, store) = open_store();
        let project = ProjectId::new();
        let [owner, requester, other] = [SeatId::new(), SeatId::new(), SeatId::new()];
        store
            .create_project(project, "Project", std::path::Path::new("/project"))
            .unwrap();
        for seat in [owner, requester, other] {
            store
                .create_seat(project, seat, &seat.to_string(), "role")
                .unwrap();
        }
        let make_task = || {
            let task = TaskId::new();
            store
                .create_task_with_input(crate::CreateTaskWithInput {
                    project,
                    task,
                    title: "Work".into(),
                    owner,
                    input: vec![Message::from_text(Role::User, "work")],
                })
                .unwrap();
            task
        };
        let earlier_task = make_task();
        let earlier_run = RunId::new();
        store
            .begin_run(&NewRun {
                id: earlier_run,
                target: RunTarget::Project {
                    project,
                    task: earlier_task,
                },
                seat: owner,
                route_id: "route".into(),
                model: "model".into(),
            })
            .unwrap();
        store
            .finish_run(earlier_run, RunState::Completed, owner, None)
            .unwrap();
        let task = make_task();
        store
            .with_connection(|db| {
                db.execute(
                    "UPDATE tasks SET requester_seat=?2 WHERE id=?1",
                    params![task.to_string(), requester.to_string()],
                )?;
                Ok(())
            })
            .unwrap();
        let run = RunId::new();
        store
            .begin_run(&NewRun {
                id: run,
                target: RunTarget::Project { project, task },
                seat: owner,
                route_id: "route".into(),
                model: "model".into(),
            })
            .unwrap();
        store
            .stop_pending_seat_work(project, None, &[task])
            .unwrap();
        assert_eq!(
            store.work_snapshot(project, task, 1).unwrap().state,
            TaskState::Pending
        );
        let pending = |from_seat, work| PendingMessage {
            id: MessageId::new(),
            seat: owner,
            work,
            from_seat,
            text: "message".into(),
            display_text: None,
            created_at: Timestamp::now(),
            user_message: None,
        };
        let unrelated = pending(other, Some((project, make_task())));
        let delegated = make_task();
        store.with_connection(|db| {
            db.execute("UPDATE tasks SET requester_seat=?2,requester_run=?3,reply_message_id=?4 WHERE id=?1", params![delegated.to_string(), owner.to_string(), earlier_run.to_string(), unrelated.id.to_string()])?;
            Ok(())
        }).unwrap();
        store.insert_pending_message(&unrelated, None).unwrap();
        let has_waiting_messages = || {
            store
                .next_call_messages(Some(project), owner)
                .unwrap()
                .is_some_and(|(id, ids)| id == run && !ids.ready.is_empty())
        };
        assert!(!has_waiting_messages());
        assert!(
            store
                .claim_waiting_messages(run, crate::AttemptId::FIRST)
                .unwrap()
                .is_empty()
        );
        let notice = pending(other, None);
        store
            .insert_notice(&notice, Some(project), None, &[])
            .unwrap();
        assert!(has_waiting_messages());
        assert_eq!(
            store
                .claim_waiting_messages(run, crate::AttemptId::FIRST)
                .unwrap()[0]
                .id(),
            notice.id
        );
        assert!(!has_waiting_messages());
        let same_requester = pending(requester, Some((project, make_task())));
        store.insert_pending_message(&same_requester, None).unwrap();
        assert!(!has_waiting_messages());
        assert!(
            store
                .claim_waiting_messages(run, crate::AttemptId::FIRST)
                .unwrap()
                .is_empty()
        );
        assert!(!has_waiting_messages());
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
        let has_waiting_messages = || {
            store
                .next_call_messages(Some(project), seat)
                .unwrap()
                .is_some_and(|(id, ids)| id == run && !ids.ready.is_empty())
        };
        assert!(has_waiting_messages());
        assert_eq!(claim()[0].id(), pending.id);
        assert!(!has_waiting_messages());
        assert!(claim().is_empty());
        assert!(store.pending_messages(Some(project)).unwrap().is_empty());
        assert_eq!(
            store.transcripts_for_run(run).unwrap()[0].message.id(),
            pending.id
        );
        assert_eq!(
            store
                .finish_run(run, hull_core::RunState::Cancelled, seat, None)
                .unwrap(),
            std::slice::from_ref(&pending)
        );
        assert_eq!(store.pending_messages(Some(project)).unwrap(), [pending]);
    }
}
