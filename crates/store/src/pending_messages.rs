use crate::{
    CreateWorkInput, TransactionBehavior,
    work_creation::{persist_create_work, validate_task_input_artifact},
};
use crate::{Store, StoreError, parse_id, parse_timestamp, seat_view::timestamp_text};
use hull_core::{
    ArtifactRef, ContentBlock, ContentHash, Message, MessageId, ProjectId, Role, RunId, RunState,
    SeatId, TaskId, Timestamp, WorkExecutionInputV1,
};
use rusqlite::{OptionalExtension, params};

/// A message to a seat that has not yet been handed to that seat's turn.
#[derive(Clone, Debug, Eq, PartialEq)]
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
}

pub(super) fn framed_pending_text(
    transaction: &rusqlite::Transaction<'_>,
    pending: &PendingMessage,
) -> Result<(String, String), StoreError> {
    let (sender, label) = sender_label(
        transaction,
        pending.work.map(|(project, _)| project),
        pending.from_seat,
    )?;
    Ok((format!("Message from {sender}:\n\n{}", pending.text), label))
}

fn sender_label(
    connection: &rusqlite::Connection,
    recipient_project: Option<ProjectId>,
    from_seat: SeatId,
) -> Result<(String, String), StoreError> {
    let is_hull_lead: bool = connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM seats WHERE id=?1 AND project_id IS NULL AND role='lead')",
        [from_seat.to_string()],
        |row| row.get(0),
    )?;
    if is_hull_lead {
        return Ok(("Hull, the Hull lead".to_owned(), "Hull".to_owned()));
    }
    let sender: Option<(String, Option<String>, Option<String>)> = connection.query_row(
        "SELECT seats.name, projects.id, projects.name FROM seats LEFT JOIN projects ON projects.id=seats.project_id WHERE seats.id=?1",
        [from_seat.to_string()],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
    ).optional()?;
    Ok(match sender {
        Some((name, Some(project_id), Some(_)))
            if recipient_project.is_some_and(|id| id.to_string() == project_id) =>
        {
            (format!("{name} (a teammate on this project)"), name)
        }
        Some((name, Some(project_id), Some(project))) if recipient_project.is_some() => (
            format!(
                "{name} on {project} (reply using project_id {project_id} and seat_id {from_seat})"
            ),
            name,
        ),
        Some((name, _, Some(project))) => (format!("{name} on {project}"), name),
        Some((name, _, _)) => (name.clone(), name),
        None => (from_seat.to_string(), from_seat.to_string()),
    })
}

impl Store {
    /// Returns the sender identity used in messages and their pinned execution inputs.
    ///
    /// # Errors
    /// Returns an error if the sender cannot be read.
    pub fn message_sender_label(
        &self,
        recipient_project: Option<ProjectId>,
        from_seat: SeatId,
    ) -> Result<(String, String), StoreError> {
        self.with_connection(|connection| sender_label(connection, recipient_project, from_seat))
    }

    /// Records a message and, for a project seat, the task that will receive it in one transaction.
    ///
    /// # Errors
    /// Returns an error if the seat does not exist or the write fails.
    pub fn insert_pending_message(
        &self,
        message: &PendingMessage,
        work: Option<&CreateWorkInput>,
        input: Option<&ArtifactRef>,
    ) -> Result<(), StoreError> {
        self.insert_pending_message_inner(message, work, input, None)
    }

    /// Records a message only while its sender's run still owns its project.
    ///
    /// # Errors
    /// Returns an error if the run, sender or target is invalid, or persistence fails.
    pub fn insert_pending_message_for_run(
        &self,
        message: &PendingMessage,
        work: Option<&CreateWorkInput>,
        input: Option<&ArtifactRef>,
        run: RunId,
    ) -> Result<(), StoreError> {
        self.insert_pending_message_inner(message, work, input, Some(run))
    }

    #[expect(
        clippy::too_many_lines,
        reason = "Keep run and target authorization, work input validation and message insertion in one transaction."
    )]
    fn insert_pending_message_inner(
        &self,
        message: &PendingMessage,
        work: Option<&CreateWorkInput>,
        input: Option<&ArtifactRef>,
        run: Option<RunId>,
    ) -> Result<(), StoreError> {
        if input.is_some() && work.is_none() {
            return Err(StoreError::InvalidWorkExecutionInput);
        }
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some(run) = run {
                let record = crate::runs::load_run(&transaction, run)?;
                if let Some(project) = record.context.project() {
                    crate::runs::validate_run_owner(&transaction, run, project, message.from_seat)?;
                    crate::work_validation::validate_seat_membership(&transaction, project, message.from_seat)?;
                } else {
                    if record.context.owner != message.from_seat || record.state != RunState::Running {
                        return Err(StoreError::WrongOwner);
                    }
                    crate::seat_view::validate_seat_scope(&transaction, None, message.from_seat)
                        .map_err(|error| match error {
                            StoreError::SeatNotFound => StoreError::WrongOwner,
                            other => other,
                        })?;
                }
                if let Some((project, _)) = message.work {
                    crate::work_validation::validate_seat_membership(&transaction, project, message.seat)?;
                    let active: bool = transaction.query_row(
                        "SELECT EXISTS(SELECT 1 FROM projects WHERE id=?1 AND archived_at IS NULL)",
                        [project.to_string()], |row| row.get(0),
                    )?;
                    if !active { return Err(StoreError::ProjectNotFound); }
                } else {
                    crate::seat_view::validate_seat_scope(&transaction, None, message.seat)?;
                }
            }
            if let Some(work) = work {
                if message.work != Some((work.scope.project(), work.task)) || message.seat != work.owner {
                    return Err(StoreError::InvalidWorkExecutionInput);
                }
                persist_create_work(&transaction, work)?;
                if let Some(input) = input {
                    validate_task_input_artifact(work.scope.project(), input)?;
                    let (text, sender) = framed_pending_text(&transaction, message)?;
                    let mut framed = Message::new(message.id, Role::User, vec![ContentBlock::Text { text }]);
                    if let Some(display) = &message.display_text {
                        framed = framed.with_display_text(display.clone());
                    }
                    let with_sender = WorkExecutionInputV1 {
                        version: 1,
                        messages: vec![framed.clone().with_sender_label(sender)],
                    };
                    let unlabelled = WorkExecutionInputV1 { version: 1, messages: vec![framed] };
                    if input.content_hash != ContentHash::sha256(&serde_json::to_vec(&with_sender)?)
                        && input.content_hash != ContentHash::sha256(&serde_json::to_vec(&unlabelled)?)
                    {
                        return Err(StoreError::InvalidWorkExecutionInput);
                    }
                    transaction.execute(
                        "UPDATE tasks SET execution_input_revision=1,execution_input_json=?2 WHERE id=?1",
                        params![work.task.to_string(), serde_json::to_string(input)?],
                    )?;
                }
            }
            transaction.execute(
                "INSERT INTO pending_messages(id, seat_id, task_id, from_seat, text, display_text, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![
                    message.id.to_string(),
                    message.seat.to_string(),
                    message.work.map(|(_, task)| task.to_string()),
                    message.from_seat.to_string(),
                    message.text,
                    message.display_text,
                    timestamp_text(message.created_at),
                ],
            )?;
            transaction.commit()?;
            Ok(())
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
        self.with_connection(|connection| {
            let mut statement = connection.prepare(
                "SELECT pending_messages.id, pending_messages.seat_id, pending_messages.task_id, pending_messages.from_seat, pending_messages.text, pending_messages.display_text, pending_messages.created_at
                 FROM pending_messages JOIN seats ON seats.id = pending_messages.seat_id
                 WHERE seats.project_id IS ?1
                 ORDER BY pending_messages.created_at, pending_messages.id",
            )?;
            let rows = statement.query_map([project.map(|project| project.to_string())], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, Option<String>>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, String>(4)?,
                    row.get::<_, Option<String>>(5)?,
                    row.get::<_, String>(6)?,
                ))
            })?;
            let mut messages = Vec::new();
            for row in rows {
                let (id, seat, task, from_seat, text, display_text, created_at) = row?;
                messages.push(PendingMessage {
                    id: parse_id(&id)?,
                    seat: parse_id(&seat)?,
                    work: project
                        .zip(task.as_deref().map(parse_id).transpose()?),
                    from_seat: parse_id(&from_seat)?,
                    text,
                    display_text,
                    created_at: parse_timestamp(&created_at)?,
                });
            }
            Ok(messages)
        })
    }
}
