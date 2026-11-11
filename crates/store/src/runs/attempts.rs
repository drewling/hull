use super::{
    AttemptId, CommandId, DomainEvent, InterruptedRunDecisionLink, RunId, RunRecord, RunState,
    RunTarget, Store, StoreError, Transaction, TransactionBehavior, append_run_event,
    execution_source_queue_item_id, load_run, run_conflict, start_occurrence,
};
use hull_core::Message;
use rusqlite::params;

impl Store {
    /// Starts the next attempt of a running or interrupted run with the new route and model.
    ///
    /// # Errors
    /// Returns an invalid transition, stale decision link, owner error, or database error.
    pub fn next_attempt(
        &self,
        run: RunId,
        route_id: &str,
        model: &str,
        decision_link: Option<&InterruptedRunDecisionLink>,
    ) -> Result<AttemptId, StoreError> {
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let record = load_run(&transaction, run)?;
            let attempt = advance_attempt(&transaction, &record, route_id, model, decision_link)?;
            transaction.commit()?;
            Ok(attempt)
        })
    }

    /// Switches a running run's route and commits its transcript notice atomically.
    ///
    /// # Errors
    /// Returns an invalid transition, owner error, or database error without changing either.
    pub fn switch_route(
        &self,
        run: RunId,
        route_id: &str,
        model: &str,
        notice: Message,
    ) -> Result<AttemptId, StoreError> {
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let record = load_run(&transaction, run)?;
            if record.state != RunState::Running {
                return Err(StoreError::InvalidTransition);
            }
            let attempt = advance_attempt(&transaction, &record, route_id, model, None)?;
            crate::transcript::insert_transcript(&transaction, &record.context, attempt, notice)?;
            transaction.commit()?;
            Ok(attempt)
        })
    }
}

fn advance_attempt(
    transaction: &Transaction<'_>,
    record: &RunRecord,
    route_id: &str,
    model: &str,
    decision_link: Option<&InterruptedRunDecisionLink>,
) -> Result<AttemptId, StoreError> {
    let context = &record.context;
    let run = context.run;
    if let RunTarget::Project { project, task } = context.target {
        if execution_source_queue_item_id(transaction, task, context.owner)?
            != record.source_queue_item_id
        {
            return Err(StoreError::WrongOwner);
        }
        if let Some(link) = decision_link
            && (link.run != run
                || crate::decision::load_current_link(transaction, project, link.decision)?
                    .as_ref()
                    != Some(link))
        {
            return Err(StoreError::InvalidTransition);
        }
    }
    let restarting = match record.state {
        RunState::Running => false,
        RunState::Interrupted => true,
        _ => return Err(StoreError::InvalidTransition),
    };
    let attempt = record.attempt.next().ok_or(StoreError::LimitExceeded)?;
    if restarting {
        transaction
            .execute(
                "UPDATE runs SET state='running',ended_at=NULL,error=NULL WHERE id=?1",
                [run.to_string()],
            )
            .map_err(run_conflict)?;
        start_occurrence(transaction, context)?;
        append_run_event(
            transaction,
            context,
            CommandId::new(),
            DomainEvent::RunTransitioned {
                run,
                state: RunState::Running,
            },
        )?;
    }
    transaction.execute(
        "UPDATE runs SET attempt=?2,route_id=?3,model=?4 WHERE id=?1",
        params![run.to_string(), attempt.get(), route_id, model],
    )?;
    Ok(attempt)
}
