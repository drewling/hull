use super::{DecisionRecord, load_decision_record};
use crate::{Store, StoreError, parse_attempt_state, parse_run_state};
use hull_core::{
    AggregateId, AttemptId, AttemptState, DecisionId, DomainEvent, EventCursor, EventEnvelope,
    JournalScope, ProjectId, RunContext, RunId, RunState, RunStopReason, Scope,
};
use rusqlite::{OptionalExtension, Transaction, params};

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
        && !is_current_interrupted_attempt(
            transaction,
            project,
            record.snapshot.request.scope,
            candidate,
        )?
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
    let Some(first_cursor) = created_cursor.get().checked_sub(3) else {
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
    let mut events = Vec::with_capacity(4);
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
    let [attempt_event, run_event, stop_event, decision_event] = events else {
        return None;
    };
    let first_cursor = record.created_cursor.get().checked_sub(3)?;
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
    let (run, attempt) = match (&attempt_event.aggregate, &attempt_event.event) {
        (
            AggregateId::Attempt(aggregate_attempt),
            DomainEvent::AttemptTransitioned {
                run,
                attempt,
                state: AttemptState::Interrupted,
                ..
            },
        ) if aggregate_attempt == attempt => (*run, *attempt),
        _ => return None,
    };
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
    scope: Scope,
    link: &InterruptedRunDecisionLink,
) -> Result<bool, StoreError> {
    let current: Option<(String, String, String, String)> = transaction
        .query_row(
            "SELECT r.state,a.attempt_id,a.state,r.context_json
             FROM runs r JOIN attempts a ON a.run_id=r.id
             WHERE r.id=?1 AND r.project_id=?2 ORDER BY a.rowid DESC LIMIT 1",
            params![link.run.to_string(), project.to_string()],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .optional()?;
    let Some((run_state, latest_attempt, attempt_state, context_json)) = current else {
        return Ok(false);
    };
    let Ok(context) = serde_json::from_str::<RunContext>(&context_json) else {
        return Ok(false);
    };
    Ok(context.run == link.run
        && context.scope == scope
        && parse_run_state(&run_state).ok() == Some(RunState::Interrupted)
        && latest_attempt == link.attempt.to_string()
        && parse_attempt_state(&attempt_state).ok() == Some(AttemptState::Interrupted))
}
