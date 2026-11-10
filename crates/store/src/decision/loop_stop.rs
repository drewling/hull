use super::{DecisionRecord, load_decision_record};
use crate::{Store, StoreError, load_run};
use hull_core::{
    AggregateId, AttemptId, DecisionId, DomainEvent, EventCursor, EventEnvelope, JournalScope,
    ProjectId, RunId, RunState, RunStopReason,
};
use rusqlite::{Transaction, params};

/// Exact, still-current link between a user decision and the interrupted run it stopped.
#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize)]
pub struct InterruptedRunDecisionLink {
    pub decision: DecisionId,
    pub run: RunId,
    pub attempt: AttemptId,
    pub reason: RunStopReason,
    pub command_id: hull_core::CommandId,
    pub decision_created_cursor: EventCursor,
}

impl Store {
    /// Finds the interrupted run linked to a decision created by `stop_run_with_decision`.
    ///
    /// The decision creation cursor, exact four-event window, and current run/latest-attempt state
    /// are read from one SQLite snapshot. An absent, ambiguous, or stale relationship returns
    /// `None`. Malformed stored data never yields a link.
    ///
    /// # Errors
    /// Returns an error if the database or persisted decision cannot be read.
    pub fn interrupted_run_for_decision(
        &self,
        project: ProjectId,
        decision: DecisionId,
    ) -> Result<Option<InterruptedRunDecisionLink>, StoreError> {
        self.with_connection(|connection| {
            let transaction = connection.unchecked_transaction()?;
            let link = load_current_link(&transaction, project, decision)?;
            transaction.commit()?;
            Ok(link)
        })
    }
}

pub(crate) fn load_current_link(
    transaction: &Transaction<'_>,
    project: ProjectId,
    decision: DecisionId,
) -> Result<Option<InterruptedRunDecisionLink>, StoreError> {
    let record = match load_decision_record(transaction, project, decision) {
        Ok(record) => record,
        Err(StoreError::DecisionNotFound) => return Ok(None),
        Err(error) => return Err(error),
    };
    let events = load_stop_events(transaction, project, record.created_cursor)?;
    let link = match_stop_events(project, decision, &record, &events);
    if let Some(candidate) = &link
        && !is_current_interrupted_attempt(transaction, project, candidate)?
    {
        return Ok(None);
    }
    Ok(link)
}

fn load_stop_events(
    transaction: &Transaction<'_>,
    project: ProjectId,
    created_cursor: EventCursor,
) -> Result<Vec<EventEnvelope>, StoreError> {
    let Some(first_cursor) = created_cursor.get().checked_sub(2) else {
        return Ok(Vec::new());
    };
    let Ok(first_cursor) = i64::try_from(first_cursor) else {
        return Ok(Vec::new());
    };
    let Ok(last_cursor) = i64::try_from(created_cursor.get()) else {
        return Ok(Vec::new());
    };
    let mut statement = transaction.prepare(
        "SELECT payload FROM events
         WHERE project_id=?1 AND cursor BETWEEN ?2 AND ?3
         ORDER BY cursor ASC",
    )?;
    let rows = statement.query_map(
        params![project.to_string(), first_cursor, last_cursor],
        |row| row.get::<_, String>(0),
    )?;
    let mut events = Vec::with_capacity(3);
    for payload in rows {
        let Ok(event) = serde_json::from_str::<EventEnvelope>(&payload?) else {
            return Ok(Vec::new());
        };
        events.push(event);
    }
    Ok(events)
}

fn match_stop_events(
    project: ProjectId,
    decision: DecisionId,
    record: &DecisionRecord,
    events: &[EventEnvelope],
) -> Option<InterruptedRunDecisionLink> {
    let [run_event, stop_event, decision_event] = events else {
        return None;
    };
    let first_cursor = record.created_cursor.get().checked_sub(2)?;
    if events
        .iter()
        .zip(first_cursor..=record.created_cursor.get())
        .any(|(event, cursor)| {
            event.cursor.get() != cursor
                || event.scope != decision_event.scope
                || event.correlation != decision_event.correlation
        })
    {
        return None;
    }
    let DomainEvent::RunStopRecorded { run, attempt, .. } = &stop_event.event else {
        return None;
    };
    let (run, attempt) = (*run, *attempt);
    if !matches!(
        (&run_event.aggregate, &run_event.event),
        (
            AggregateId::Run(aggregate_run),
            DomainEvent::RunTransitioned {
                run: event_run,
                state: RunState::Interrupted,
            }
        ) if *aggregate_run == run && *event_run == run
    ) {
        return None;
    }
    let reason = match (&stop_event.aggregate, &stop_event.event) {
        (
            AggregateId::Run(aggregate_run),
            DomainEvent::RunStopRecorded {
                run: event_run,
                attempt: event_attempt,
                reason,
            },
        ) if *aggregate_run == run && *event_run == run && *event_attempt == attempt => *reason,
        _ => return None,
    };
    let (
        AggregateId::Decision(aggregate_decision),
        JournalScope::Project(scope),
        DomainEvent::DecisionCreated { snapshot },
    ) = (
        &decision_event.aggregate,
        &decision_event.scope,
        &decision_event.event,
    )
    else {
        return None;
    };
    if *aggregate_decision != decision
        || snapshot.request.id != decision
        || snapshot.request.id != record.snapshot.request.id
        || scope.project() != project
        || *scope != snapshot.request.scope
        || snapshot.request.scope != record.snapshot.request.scope
    {
        return None;
    }
    Some(InterruptedRunDecisionLink {
        decision,
        run,
        attempt,
        reason,
        command_id: decision_event.correlation,
        decision_created_cursor: record.created_cursor,
    })
}

fn is_current_interrupted_attempt(
    transaction: &Transaction<'_>,
    project: ProjectId,
    link: &InterruptedRunDecisionLink,
) -> Result<bool, StoreError> {
    Ok(load_run(transaction, link.run).is_ok_and(|record| {
        record.context.project() == Some(project)
            && record.state == RunState::Interrupted
            && record.attempt == link.attempt
    }))
}
