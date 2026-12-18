use super::{
    Actor, ArtifactRef, AttemptId, ProjectId, RunId, SeatId, Store, StoreError, TaskId, Timestamp,
    WorkOutcomeDeclaration, increment_work_revision, timestamp_text, validate_active_declaration,
    work_scope,
};
use rusqlite::{Transaction, TransactionBehavior, params};
use hull_core::WorkOutcomeAudience;

impl Store {
    /// Records an owner-attributed cancellation declaration for active work.
    ///
    /// The declaration is an attributed work outcome only. It leaves the task pending
    /// and does not stop generation, kill a provider, or roll back work. Runtime owns any separate generation-stop behavior.
    ///
    /// Runtime is
    /// responsible for verifying referenced bytes and hashes before calling this Store boundary.
    ///
    /// # Errors
    /// Returns an error when the run, attempt, owner, task, evidence, or
    /// reason is invalid, or when persistence fails.
    #[expect(
        clippy::too_many_arguments,
        reason = "The cancellation binds the outcome to its work revision and run identity."
    )]
    pub fn declare_work_cancelled(
        &self,
        task: TaskId,
        run: RunId,
        attempt: AttemptId,
        owner: SeatId,
        reason: String,
        evidence: Vec<ArtifactRef>,
    ) -> Result<(), StoreError> {
        super::validate_result(&reason, &evidence)?;
        let declaration = WorkOutcomeDeclaration {
            task,
            run,
            attempt,
            owner,
            result: reason,
            evidence,
            audience: WorkOutcomeAudience::Team,
        };
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let scope = work_scope(&transaction, declaration.task)?;
            let project = scope.project();
            validate_declaration(&transaction, &declaration, project)?;
            persist_declaration(&transaction, &declaration)?;
            transaction.commit()?;
            Ok(())
        })
    }
}

fn validate_declaration(
    transaction: &Transaction<'_>,
    declaration: &WorkOutcomeDeclaration,
    project: ProjectId,
) -> Result<(), StoreError> {
    let (completed, cancelled) = validate_active_declaration(transaction, declaration, project)?;
    if completed || cancelled {
        return Err(StoreError::Run(crate::RunErrorKind::InvalidTransition));
    }
    crate::work_validation::persist_work_evidence(
        transaction,
        declaration.task,
        declaration.owner,
        &declaration.evidence,
    )?;
    Ok(())
}

fn persist_declaration(
    transaction: &Transaction<'_>,
    declaration: &WorkOutcomeDeclaration,
) -> Result<(), StoreError> {
    let revision = increment_work_revision(transaction, declaration.task)?;
    let declared_at = Timestamp::now();
    super::evidence_rows::insert(
        transaction,
        declaration.task,
        hull_core::WorkOutcomeKind::Cancellation,
        &declaration.evidence,
    )?;
    transaction.execute(
        "UPDATE tasks SET cancellation_source_task_id=?2,cancellation_source_run_id=?3,cancellation_source_attempt=?4,cancellation_revision=?5,cancellation_reason=?6,cancellation_actor_json=?7,cancellation_declared_at=?8 WHERE id=?1",
        params![
            declaration.task.to_string(),
            declaration.task.to_string(),
            declaration.run.to_string(),
            declaration.attempt.get(),
            i64::try_from(revision).map_err(|source| StoreError::caused(StoreError::Persistence(crate::PersistenceError::MalformedRecord), source))?,
            declaration.result,
            serde_json::to_string(&Actor::Seat(declaration.owner))?,
            timestamp_text(declared_at),
        ],
    )?;
    crate::work_activity::append_work_activity(
        transaction,
        declaration.task,
        Actor::Seat(declaration.owner),
        crate::work_activity::WorkActivity::Cancelled,
    )?;
    Ok(())
}
