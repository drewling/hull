use super::StoreError;
use hull_core::{
    Actor, DomainEvent, EventCursor, EventEnvelope, EventId, JournalScope, ProjectId, Scope,
    Timestamp,
};
use rusqlite::{Transaction, params};

pub(super) fn append_event(
    transaction: &Transaction<'_>,
    scope: &Scope,
    actor: Actor,
    event: DomainEvent,
) -> Result<EventCursor, StoreError> {
    let event_id = EventId::new();
    let event = EventEnvelope {
        id: event_id,
        cursor: EventCursor::ZERO,
        scope: JournalScope::Project(*scope),
        actor,
        occurred_at: Timestamp::now(),
        event,
    };
    append_event_envelope(transaction, &event, Some(scope.project()))
}

fn append_event_envelope(
    transaction: &Transaction<'_>,
    event: &EventEnvelope,
    project: Option<ProjectId>,
) -> Result<EventCursor, StoreError> {
    let event_id = event.id;
    let decision_id = match &event.event {
        DomainEvent::DecisionCreated { snapshot }
        | DomainEvent::DecisionRouteAdvanced { snapshot, .. }
        | DomainEvent::DecisionCancelled { snapshot, .. } => Some(snapshot.request.id.to_string()),
        DomainEvent::DecisionAnswered { snapshot, .. } => Some(snapshot.request.id.to_string()),
        _ => None,
    };
    transaction.execute(
        "INSERT INTO events(event_id,project_id,decision_id,payload) VALUES(?1,?2,?3,?4)",
        params![
            event_id.to_string(),
            project.map(|project| project.to_string()),
            decision_id,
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
