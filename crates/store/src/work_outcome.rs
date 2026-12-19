mod cancellation;
pub(crate) mod evidence_rows;
mod paging;
pub(crate) use paging::decode_text_page;

use super::{
    Actor, ArtifactRef, AttemptId, ProjectId, RunId, SeatId, Store, StoreError, TaskId, Timestamp,
    increment_work_revision, parse_id, timestamp_text, validate_evidence_obligation,
    validate_run_attempt_owner, validate_work_not_cancelled, work_scope,
};
use hull_core::WorkOutcomeAudience;
use rusqlite::{OptionalExtension, TransactionBehavior, params};

struct WorkOutcomeDeclaration {
    task: TaskId,
    run: RunId,
    attempt: AttemptId,
    owner: SeatId,
    result: String,
    evidence: Vec<ArtifactRef>,
}

fn validate_result(result: &str, evidence: &[ArtifactRef]) -> Result<(), StoreError> {
    if result.trim().is_empty() || result.contains('\0') {
        return Err(StoreError::Work(crate::WorkErrorKind::InvalidOutcome));
    }
    if evidence
        .iter()
        .enumerate()
        .any(|(index, reference)| evidence[..index].contains(reference))
    {
        return Err(StoreError::Work(crate::WorkErrorKind::EvidenceMismatch));
    }
    Ok(())
}

impl Store {
    /// Declares a work-level result while completing its task.
    ///
    /// Runtime is
    /// responsible for verifying referenced bytes and hashes before calling this Store boundary.
    ///
    /// # Errors
    ///
    /// Returns an error when the run, attempt, owner, task, evidence,
    /// or result is invalid, or when persistence fails.
    #[expect(
        clippy::too_many_arguments,
        reason = "The declaration binds the outcome to its work revision and run identity."
    )]
    pub fn declare_work_completed(
        &self,
        task: TaskId,
        run: RunId,
        attempt: AttemptId,
        owner: SeatId,
        result: String,
        evidence: Vec<ArtifactRef>,
        audience: Option<WorkOutcomeAudience>,
    ) -> Result<(), StoreError> {
        self.declare_work_completed_with_context(
            task, run, attempt, owner, result, evidence, audience, None,
        )
    }

    /// Declares a result with its originating path context.
    ///
    /// # Errors
    /// Returns an error when the declaration or persistence fails.
    #[expect(
        clippy::too_many_arguments,
        reason = "The declaration carries its origin and authority."
    )]
    pub fn declare_work_completed_with_context(
        &self,
        task: TaskId,
        run: RunId,
        attempt: AttemptId,
        owner: SeatId,
        result: String,
        evidence: Vec<ArtifactRef>,
        audience: Option<WorkOutcomeAudience>,
        path_context: Option<hull_core::MessagePathContext>,
    ) -> Result<(), StoreError> {
        validate_result(&result, &evidence)?;
        let declaration = WorkOutcomeDeclaration {
            task,
            run,
            attempt,
            owner,
            result,
            evidence,
        };
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let scope = work_scope(&transaction, declaration.task)?;
            let project = scope.project();
            validate_declaration(&transaction, &declaration, project)?;
            persist_declaration(&transaction, &declaration, audience, path_context.as_ref())?;
            transaction.commit()?;
            Ok(())
        })
    }
}

fn validate_declaration(
    transaction: &rusqlite::Transaction<'_>,
    declaration: &WorkOutcomeDeclaration,
    project: ProjectId,
) -> Result<(), StoreError> {
    validate_work_not_cancelled(transaction, declaration.task)?;
    let (completed, _) = validate_active_declaration(transaction, declaration, project)?;
    if completed {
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

fn validate_active_declaration(
    transaction: &rusqlite::Transaction<'_>,
    declaration: &WorkOutcomeDeclaration,
    project: ProjectId,
) -> Result<(bool, bool), StoreError> {
    let run_project = validate_run_attempt_owner(
        transaction,
        declaration.run,
        declaration.attempt,
        declaration.owner,
    )?;
    if project != run_project {
        return Err(StoreError::Project(crate::ProjectErrorKind::NotFound));
    }
    let (completed, cancelled) =
        validate_evidence_obligation(transaction, declaration.task, declaration.owner)?;
    let source: Option<(String, String)> = transaction
        .query_row(
            "SELECT task_id,source_task_id FROM runs WHERE id=?1",
            [declaration.run.to_string()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    let Some((source_task, source_task_id)) = source else {
        return Err(StoreError::Run(crate::RunErrorKind::NotFound));
    };
    if parse_id::<TaskId>(&source_task)? != declaration.task
        || source_task_id != declaration.task.to_string()
    {
        return Err(StoreError::Work(crate::WorkErrorKind::WrongOwner));
    }
    Ok((completed, cancelled))
}

fn persist_declaration(
    transaction: &rusqlite::Transaction<'_>,
    declaration: &WorkOutcomeDeclaration,
    audience: Option<WorkOutcomeAudience>,
    path_context: Option<&hull_core::MessagePathContext>,
) -> Result<(), StoreError> {
    let revision = increment_work_revision(transaction, declaration.task)?;
    let declared_at = Timestamp::now();
    evidence_rows::insert(
        transaction,
        declaration.task,
        hull_core::WorkOutcomeKind::Completion,
        &declaration.evidence,
    )?;
    transaction.execute(
        "UPDATE tasks SET outcome_revision=?2,outcome_source_task_id=?1,outcome_result=?3,outcome_actor_json=?4,outcome_declared_at=?5,outcome_audience=?6,outcome_path_context=?7,state='completed' WHERE id=?1",
        params![
            declaration.task.to_string(),
            i64::try_from(revision).map_err(|source| StoreError::caused(StoreError::Persistence(crate::PersistenceError::MalformedRecord), source))?,
            declaration.result,
            serde_json::to_string(&Actor::Seat(declaration.owner))?,
            timestamp_text(declared_at),
            audience.map(WorkOutcomeAudience::as_str),
            path_context.map(serde_json::to_string).transpose()?,
        ],
    )?;
    crate::work_activity::append_work_activity(
        transaction,
        declaration.task,
        Actor::Seat(declaration.owner),
        crate::work_activity::WorkActivity::Completed,
    )?;
    Ok(())
}
