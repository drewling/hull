use crate::{CreateWorkInput, TransactionBehavior, work_creation::persist_create_work};
use crate::{Store, StoreError, parse_id, parse_timestamp, seat_view::timestamp_text};
use hull_core::{MessageId, ProjectId, SeatId, TaskId, Timestamp};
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
    pub created_at: Timestamp,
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
    ) -> Result<(), StoreError> {
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some(work) = work {
                persist_create_work(&transaction, work, false)?;
            }
            transaction.execute(
                "INSERT INTO pending_messages(id, seat_id, task_id, from_seat, text, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![
                    message.id.to_string(),
                    message.seat.to_string(),
                    message.work.map(|(_, task)| task.to_string()),
                    message.from_seat.to_string(),
                    message.text,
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

    /// Removes a message once it has been handed to its seat's turn.
    ///
    /// # Errors
    /// Returns an error if the write fails.
    pub fn delete_pending_message(&self, id: MessageId) -> Result<(), StoreError> {
        self.with_connection(|connection| {
            connection.execute(
                "DELETE FROM pending_messages WHERE id = ?1",
                [id.to_string()],
            )?;
            Ok(())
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
                "SELECT pending_messages.id, pending_messages.seat_id, pending_messages.task_id, pending_messages.from_seat, pending_messages.text, pending_messages.created_at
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
                    row.get::<_, String>(5)?,
                ))
            })?;
            let mut messages = Vec::new();
            for row in rows {
                let (id, seat, task, from_seat, text, created_at) = row?;
                messages.push(PendingMessage {
                    id: parse_id(&id)?,
                    seat: parse_id(&seat)?,
                    work: project
                        .zip(task.as_deref().map(parse_id).transpose()?),
                    from_seat: parse_id(&from_seat)?,
                    text,
                    created_at: parse_timestamp(&created_at)?,
                });
            }
            Ok(messages)
        })
    }
}
