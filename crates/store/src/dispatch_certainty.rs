use super::{
    Actor, AggregateId, AttemptId, CommandId, DomainEvent, RunId, SeatId, Store, StoreError,
    TransactionBehavior, append_event, load_run_context, next_aggregate_version,
    validate_run_attempt_owner,
};
use rusqlite::params;

impl Store {
    /// Durably marks a provider invocation uncertain before Runtime calls the provider.
    ///
    /// Each invocation records the current attempt's possible dispatch.
    ///
    /// # Errors
    /// Returns an error if the owner does not match the run, the attempt is not running, or the transaction
    /// cannot be committed.
    pub fn mark_provider_dispatch_possible(
        &self,
        command_id: CommandId,
        run: RunId,
        attempt: AttemptId,
        owner: SeatId,
    ) -> Result<(), StoreError> {
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            validate_run_attempt_owner(&transaction, run, attempt, owner)?;
            let context = load_run_context(&transaction, run)?;
            let updated = transaction.execute(
                "UPDATE attempts SET provider_dispatch_certainty='may_have_dispatched'
                 WHERE run_id=?1 AND attempt_id=?2 AND state='running'",
                params![run.to_string(), attempt.to_string()],
            )?;
            if updated != 1 {
                return Err(StoreError::InvalidTransition);
            }
            append_event(
                &transaction,
                &context.scope,
                AggregateId::Attempt(attempt),
                next_aggregate_version(&transaction, "attempt", &attempt.to_string())?,
                command_id,
                Actor::Seat(owner),
                DomainEvent::ProviderInvocationMayHaveDispatched { run, attempt },
            )?;
            transaction.commit()?;
            Ok(())
        })
    }
}
