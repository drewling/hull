use super::StoreError;
use hull_core::{
    Actor, AggregateId, CommandId, DomainEvent, EventCursor, EventEnvelope, EventId, JournalScope,
    ProjectId, Scope, SeatId, Timestamp,
};
use rusqlite::{OptionalExtension, Transaction, params};

pub(super) fn append_event(
    transaction: &Transaction<'_>,
    scope: &Scope,
    aggregate: AggregateId,
    aggregate_version: u64,
    command_id: CommandId,
    actor: Actor,
    event: DomainEvent,
) -> Result<EventCursor, StoreError> {
    append_event_with_scope(
        transaction,
        JournalScope::Project(*scope),
        aggregate,
        aggregate_version,
        command_id,
        actor,
        event,
    )
}

pub(super) fn append_event_with_scope(
    transaction: &Transaction<'_>,
    scope: JournalScope,
    aggregate: AggregateId,
    aggregate_version: u64,
    command_id: CommandId,
    actor: Actor,
    event: DomainEvent,
) -> Result<EventCursor, StoreError> {
    let event_id = EventId::new();
    let event = EventEnvelope {
        id: event_id,
        cursor: EventCursor::ZERO,
        schema_version: 1,
        scope,
        aggregate,
        aggregate_version,
        correlation: command_id,
        causation: None,
        actor,
        occurred_at: Timestamp::now(),
        event,
    };
    match &event.scope {
        JournalScope::Project(scope) => append_project_event(transaction, &event, scope.project()),
        JournalScope::Host => append_host_event(transaction, &event),
        JournalScope::OwnerGlobal => append_owner_global_event(transaction, &event),
    }
}

fn append_project_event(
    transaction: &Transaction<'_>,
    event: &EventEnvelope,
    project: ProjectId,
) -> Result<EventCursor, StoreError> {
    if event.scope.project() != Some(project) {
        return Err(StoreError::MalformedRecord);
    }
    append_event_envelope(transaction, event, Some(project))
}

fn append_owner_global_event(
    transaction: &Transaction<'_>,
    event: &EventEnvelope,
) -> Result<EventCursor, StoreError> {
    if event.scope != JournalScope::OwnerGlobal {
        return Err(StoreError::MalformedRecord);
    }
    append_event_envelope(transaction, event, None)
}

fn append_host_event(
    transaction: &Transaction<'_>,
    event: &EventEnvelope,
) -> Result<EventCursor, StoreError> {
    if event.scope != JournalScope::Host || event.actor != Actor::Seat(SeatId::HULL_LEAD) {
        return Err(StoreError::WrongOwner);
    }
    append_event_envelope(transaction, event, None)
}

fn append_event_envelope(
    transaction: &Transaction<'_>,
    event: &EventEnvelope,
    project: Option<ProjectId>,
) -> Result<EventCursor, StoreError> {
    let event_id = event.id;
    transaction.execute(
        "INSERT INTO events(event_id,project_id,payload) VALUES(?1,?2,?3)",
        params![
            event_id.to_string(),
            project.map(|project| project.to_string()),
            serde_json::to_string(event)?
        ],
    )?;
    let cursor = EventCursor::new(
        u64::try_from(transaction.last_insert_rowid())
            .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
    );
    let mut event = event.clone();
    event.cursor = cursor;
    transaction.execute(
        "UPDATE events SET payload=?2 WHERE cursor=?1",
        params![
            i64::try_from(cursor.get())
                .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
            serde_json::to_string(&event)?
        ],
    )?;
    Ok(cursor)
}

pub(super) fn current_cursor(transaction: &Transaction<'_>) -> Result<EventCursor, StoreError> {
    let cursor: i64 =
        transaction.query_row("SELECT COALESCE(MAX(cursor),0) FROM events", [], |row| {
            row.get(0)
        })?;
    Ok(EventCursor::new(u64::try_from(cursor).map_err(
        |source| StoreError::caused(StoreError::MalformedRecord, source),
    )?))
}
