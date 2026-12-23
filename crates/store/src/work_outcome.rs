mod cancellation;
pub(crate) mod evidence_rows;
mod paging;
pub(crate) use paging::decode_text_page;

use super::{
    Actor, ArtifactRef, AttemptId, ProjectId, RunId, SeatId, Store, StoreError, TaskId, Timestamp,
    increment_work_revision, timestamp_text, validate_evidence_obligation,
    validate_run_attempt_owner, validate_work_not_cancelled, work_scope,
};
use rusqlite::{OptionalExtension, params};

pub(crate) struct WorkOutcomeDeclaration {
    pub(crate) task: TaskId,
    pub(crate) run: RunId,
    pub(crate) attempt: AttemptId,
    pub(crate) owner: SeatId,
    pub(crate) result: String,
    pub(crate) evidence: Vec<ArtifactRef>,
}

pub(crate) fn validate_result(result: &str, evidence: &[ArtifactRef]) -> Result<(), StoreError> {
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

pub(crate) fn validate_declaration(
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
    let source: Option<(Option<String>, Option<String>)> = transaction
        .query_row(
            "SELECT task_id,source_task_id FROM runs WHERE id=?1",
            [declaration.run.to_string()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    let Some((source_task, source_task_id)) = source else {
        return Err(StoreError::Run(crate::RunErrorKind::NotFound));
    };
    let context = crate::runs::load_run(transaction, declaration.run)?.context;
    let joined = context.task() != Some(declaration.task)
        && crate::pending_messages::served_tasks(transaction, &context)?
            .contains(&declaration.task);
    if !joined
        && (source_task.as_deref() != Some(declaration.task.to_string().as_str())
            || source_task_id != source_task)
    {
        return Err(StoreError::Work(crate::WorkErrorKind::WrongOwner));
    }
    Ok((completed, cancelled))
}

pub(crate) fn persist_declaration(
    transaction: &rusqlite::Transaction<'_>,
    declaration: &WorkOutcomeDeclaration,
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
        "UPDATE tasks SET outcome_revision=?2,outcome_source_task_id=?1,outcome_result=?3,outcome_actor_json=?4,outcome_declared_at=?5,outcome_path_context=?6,state='completed' WHERE id=?1",
        params![
            declaration.task.to_string(),
            i64::try_from(revision).map_err(|source| StoreError::caused(StoreError::Persistence(crate::PersistenceError::MalformedRecord), source))?,
            declaration.result,
            serde_json::to_string(&Actor::Seat(declaration.owner))?,
            timestamp_text(declared_at),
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
