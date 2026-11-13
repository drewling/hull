use crate::{
    CreateWorkInput, TransactionBehavior, append_event,
    work_creation::{persist_create_work, validate_task_input_artifact},
};
use crate::{Store, StoreError, parse_id, parse_timestamp, seat_view::timestamp_text};
use hull_core::{
    Actor, ArtifactRef, ContentBlock, ContentHash, DomainEvent, Message, MessageId, ProjectId,
    Role, SeatId, TaskId, Timestamp, WorkExecutionInputV1,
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
    let (sender, label) = if pending.from_seat == SeatId::HULL_LEAD {
        ("Hull, the Hull lead".to_owned(), "Hull".to_owned())
    } else if let Some((project, _)) = pending.work {
        let name: Option<String> = transaction
            .query_row(
                "SELECT name FROM seats WHERE id=?1 AND project_id=?2",
                params![pending.from_seat.to_string(), project.to_string()],
                |row| row.get(0),
            )
            .optional()?;
        let label = name.unwrap_or_else(|| pending.from_seat.to_string());
        (format!("{label} (a teammate on this project)"), label)
    } else {
        let label: Option<(String, Option<String>)> = transaction.query_row(
            "SELECT seats.name, projects.name FROM seats LEFT JOIN projects ON projects.id=seats.project_id WHERE seats.id=?1",
            [pending.from_seat.to_string()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        ).optional()?;
        match label {
            Some((name, Some(project))) => (format!("{name} on {project}"), name),
            Some((name, None)) => (name.clone(), name),
            None => (pending.from_seat.to_string(), pending.from_seat.to_string()),
        }
    };
    Ok((format!("Message from {sender}:\n\n{}", pending.text), label))
}

impl Store {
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
        if input.is_some() && work.is_none() {
            return Err(StoreError::InvalidWorkExecutionInput);
        }
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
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
                    append_event(
                        &transaction,
                        &work.scope,
                        Actor::Seat(message.from_seat),
                        DomainEvent::WorkExecutionInputPinned { task: work.task, revision: 1, artifact: input.clone() },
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
