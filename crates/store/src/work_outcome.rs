mod cancellation;
mod paging;
pub use paging::WorkEvidenceArtifactPageAuthorization;
pub(crate) use paging::decode_text_page;

use super::{
    Actor, ArtifactRef, AttemptId, ProjectId, RunId, SeatId, Store, StoreError, TaskId, Timestamp,
    increment_work_revision, parse_id, timestamp_text, validate_evidence_obligation,
    validate_run_attempt_owner, validate_work_not_cancelled, work_scope,
};
use rusqlite::{OptionalExtension, TransactionBehavior, params};

pub const MAX_WORK_OUTCOME_PAYLOAD_BYTES: usize = 64 * 1024;
pub const MAX_WORK_OUTCOME_BYTES: usize = MAX_WORK_OUTCOME_PAYLOAD_BYTES;
struct WorkOutcomeDeclaration {
    task: TaskId,
    run: RunId,
    attempt: AttemptId,
    owner: SeatId,
    result: String,
    evidence: Vec<ArtifactRef>,
}

fn validate_result(result: &str, evidence: &[ArtifactRef]) -> Result<(), StoreError> {
    if result.trim().is_empty() || result.contains('\0') || result.len() > MAX_WORK_OUTCOME_BYTES {
        return Err(StoreError::InvalidWorkOutcomeInput);
    }
    if evidence
        .iter()
        .enumerate()
        .any(|(index, reference)| evidence[..index].contains(reference))
    {
        return Err(StoreError::WorkEvidenceMismatch);
    }
    if !hull_core::json_size::serialized_json_fits(
        &(result, evidence),
        MAX_WORK_OUTCOME_PAYLOAD_BYTES,
    )? {
        return Err(StoreError::LimitExceeded);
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
            persist_declaration(&transaction, &declaration)?;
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
    validate_active_declaration(transaction, declaration, project)?;
    let already_declared: bool = transaction.query_row(
        "SELECT EXISTS(SELECT 1 FROM tasks WHERE id=?1 AND outcome_revision IS NOT NULL)",
        [declaration.task.to_string()],
        |row| row.get(0),
    )?;
    if already_declared {
        return Err(StoreError::InvalidTransition);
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
) -> Result<(), StoreError> {
    let run_project = validate_run_attempt_owner(
        transaction,
        declaration.run,
        declaration.attempt,
        declaration.owner,
    )?;
    if project != run_project {
        return Err(StoreError::ProjectNotFound);
    }
    validate_evidence_obligation(transaction, declaration.task, declaration.owner)?;
    let source: Option<(String, String, i64, String)> = transaction
        .query_row(
            "SELECT task_id,source_task_id,attempt,state FROM runs WHERE id=?1",
            [declaration.run.to_string()],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .optional()?;
    let Some((source_task, source_task_id, current_attempt, run_state)) = source else {
        return Err(StoreError::RunNotFound);
    };
    if parse_id::<TaskId>(&source_task)? != declaration.task
        || source_task_id != declaration.task.to_string()
        || current_attempt != i64::from(declaration.attempt.get())
        || run_state != "running"
    {
        return Err(StoreError::WrongOwner);
    }
    let pending_count: i64 = transaction.query_row(
        "SELECT COUNT(*) FROM tasks WHERE id=?1 AND owner IS NOT NULL AND state='pending'",
        [declaration.task.to_string()],
        |row| row.get(0),
    )?;
    if pending_count != 1 {
        return Err(StoreError::WorkIncomplete);
    }
    Ok(())
}

fn persist_declaration(
    transaction: &rusqlite::Transaction<'_>,
    declaration: &WorkOutcomeDeclaration,
) -> Result<(), StoreError> {
    let revision = increment_work_revision(transaction, declaration.task)?;
    let declared_at = Timestamp::now();
    let changed = transaction.execute(
        "UPDATE tasks SET outcome_revision=?3,outcome_source_task_id=?1,outcome_result=?4,outcome_actor_json=?5,outcome_declared_at=?6,outcome_evidence_json=?7,state='completed' WHERE id=?1 AND owner=?2 AND state='pending' AND blocked_reason IS NULL",
        params![
            declaration.task.to_string(),
            declaration.owner.to_string(),
            i64::try_from(revision).map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
            declaration.result,
            serde_json::to_string(&Actor::Seat(declaration.owner))?,
            timestamp_text(declared_at),
            serde_json::to_string(&declaration.evidence)?,
        ],
    )?;
    if changed != 1 {
        return Err(StoreError::TaskNotActive);
    }
    crate::work_activity::append_work_activity(
        transaction,
        declaration.task,
        Actor::Seat(declaration.owner),
        crate::work_activity::WorkActivity::Completed,
    )?;
    Ok(())
}
