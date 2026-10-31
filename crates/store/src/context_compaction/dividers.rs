use super::nonnegative_u64;
use crate::{
    AggregateId, AttemptId, ContentHash, DomainEvent, EventCursor, EventEnvelope, ProjectId, RunId,
    SeatId, Store, StoreError, Timestamp,
};
use rusqlite::{Transaction, TransactionBehavior, params};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ContextCheckpointDivider {
    pub project: ProjectId,
    pub seat: SeatId,
    pub revision: u64,
    pub checkpoint_hash: ContentHash,
    pub parent_hash: Option<ContentHash>,
    pub source_run: RunId,
    pub source_attempt: AttemptId,
    pub cursor: EventCursor,
    pub occurred_at: Timestamp,
    pub kind: ContextCheckpointDividerKind,
    pub invalidated: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ContextCheckpointDividerKind {
    Automatic,
    Manual,
}

impl Store {
    /// Lists durable transcript dividers for automatic and manual checkpoint admissions.
    ///
    /// Results are ordered by the committed project event cursor. Invalidated dividers remain in
    /// the history and are marked so transcript consumers can render the durable admission order
    /// without treating an invalidated summary as active context.
    ///
    /// # Errors
    /// Returns `SeatNotFound` when the seat is outside the project and a database or record
    /// decoding error when the event journal is malformed.
    pub fn context_checkpoint_dividers(
        &self,
        project: ProjectId,
        seat: SeatId,
    ) -> Result<Vec<ContextCheckpointDivider>, StoreError> {
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
            let belongs: bool = transaction.query_row(
                "SELECT EXISTS(SELECT 1 FROM seats WHERE id=?1 AND project_id=?2)",
                params![seat.to_string(), project.to_string()],
                |row| row.get(0),
            )?;
            if !belongs {
                return Err(StoreError::SeatNotFound);
            }
            let event_rows = checkpoint_admission_events(&transaction, project, seat)?;
            let mut dividers = Vec::new();
            for (stored_cursor, payload) in event_rows {
                let envelope: EventEnvelope = serde_json::from_str(&payload)?;
                let cursor = EventCursor::new(nonnegative_u64(stored_cursor)?);
                if envelope.cursor != cursor
                    || envelope.scope.project() != Some(project)
                    || envelope.aggregate != AggregateId::Seat(seat)
                {
                    return Err(StoreError::MalformedRecord);
                }
                let (kind, revision, checkpoint_hash, parent_hash, source_run, source_attempt) =
                    match envelope.event {
                        DomainEvent::ContextCheckpointAutomaticallyAdmitted {
                            revision,
                            checkpoint_hash,
                            parent_hash,
                            source_run,
                            source_attempt,
                        } => (
                            ContextCheckpointDividerKind::Automatic,
                            revision,
                            checkpoint_hash,
                            parent_hash,
                            source_run,
                            source_attempt,
                        ),
                        DomainEvent::ContextCheckpointManuallyAdmitted {
                            revision,
                            checkpoint_hash,
                            parent_hash,
                            source_run,
                            source_attempt,
                        } => (
                            ContextCheckpointDividerKind::Manual,
                            revision,
                            checkpoint_hash,
                            parent_hash,
                            source_run,
                            source_attempt,
                        ),
                        _ => continue,
                    };
                let db_revision = i64::try_from(revision)
                    .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?;
                let invalidated: bool = transaction.query_row(
                    "SELECT EXISTS(
                         SELECT 1 FROM context_compaction_checkpoint_invalidations
                          WHERE project_id=?1 AND seat_id=?2
                            AND checkpoint_revision=?3 AND checkpoint_hash=?4
                     )",
                    params![
                        project.to_string(),
                        seat.to_string(),
                        db_revision,
                        checkpoint_hash.to_string(),
                    ],
                    |row| row.get(0),
                )?;
                dividers.push(ContextCheckpointDivider {
                    project,
                    seat,
                    revision,
                    checkpoint_hash,
                    parent_hash,
                    source_run,
                    source_attempt,
                    cursor,
                    occurred_at: envelope.occurred_at,
                    kind,
                    invalidated,
                });
            }
            transaction.commit()?;
            Ok(dividers)
        })
    }
}

fn checkpoint_admission_events(
    transaction: &Transaction<'_>,
    project: ProjectId,
    seat: SeatId,
) -> Result<Vec<(i64, String)>, StoreError> {
    let mut statement = transaction.prepare(
        "SELECT cursor,payload FROM events
          WHERE project_id=?1
            AND json_extract(payload,'$.aggregate.kind')='seat'
            AND json_extract(payload,'$.aggregate.id')=?2
            AND json_extract(payload,'$.event.kind') IN (
                'context_checkpoint_automatically_admitted',
                'context_checkpoint_manually_admitted'
            )
          ORDER BY cursor ASC",
    )?;
    let rows = statement.query_map(params![project.to_string(), seat.to_string()], |row| {
        Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
    })?;
    Ok(rows.collect::<Result<Vec<_>, _>>()?)
}
