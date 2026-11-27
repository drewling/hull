use super::{
    AttemptId, RunId, RunState, RunTarget, Store, StoreError, TransactionBehavior,
    execution_source_task_id, load_run,
};
use hull_core::Message;
use rusqlite::params;

impl Store {
    /// Switches a running run's route and commits its transcript notice atomically.
    ///
    /// # Errors
    /// Returns an invalid transition, owner error, or database error without changing either.
    pub fn switch_route(
        &self,
        run: RunId,
        route_id: &str,
        model: &str,
        notice: &Message,
    ) -> Result<AttemptId, StoreError> {
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let record = load_run(&transaction, run)?;
            if record.state != RunState::Running {
                return Err(StoreError::Run(crate::RunErrorKind::InvalidTransition));
            }
            let context = &record.context;
            if let RunTarget::Project { task, .. } = context.target
                && execution_source_task_id(&transaction, task, context.owner, None)?
                    != record.source_task_id
            {
                return Err(StoreError::Work(crate::WorkErrorKind::WrongOwner));
            }
            let attempt = record
                .attempt
                .next()
                .ok_or(StoreError::Read(crate::ReadErrorKind::LimitExceeded))?;
            transaction.execute(
                "UPDATE runs SET attempt=?2,route_id=?3,model=?4 WHERE id=?1",
                params![run.to_string(), attempt.get(), route_id, model],
            )?;
            crate::transcript::insert_transcript(&transaction, &record.context, attempt, notice)?;
            transaction.commit()?;
            Ok(attempt)
        })
    }
}
