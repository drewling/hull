use super::{
    Actor, ArtifactRef, ProjectId, Scope, SeatId, StoreError, TaskId, TaskState, Timestamp,
    WorkEvidenceRecord, parse_id, validate_project_exists,
};
use rusqlite::{OptionalExtension, Transaction, params};

pub(super) fn validate_seat_membership(
    transaction: &Transaction<'_>,
    project: ProjectId,
    seat: SeatId,
) -> Result<(), StoreError> {
    let exists: bool = transaction.query_row(
        "SELECT EXISTS(SELECT 1 FROM seats WHERE id=?1 AND project_id=?2)",
        params![seat.to_string(), project.to_string()],
        |row| row.get(0),
    )?;
    if exists {
        Ok(())
    } else {
        Err(StoreError::SeatNotFound)
    }
}

pub(super) fn validate_scope_parents(
    transaction: &Transaction<'_>,
    scope: &Scope,
) -> Result<(), StoreError> {
    validate_project_exists(transaction, scope.project())?;
    if let Some(mission) = scope.mission() {
        let exists: bool = transaction.query_row(
            "SELECT EXISTS(SELECT 1 FROM missions WHERE id=?1 AND project_id=?2)",
            params![mission.to_string(), scope.project().to_string()],
            |row| row.get(0),
        )?;
        if !exists {
            return Err(StoreError::MissionNotFound);
        }
    }
    if let Some(slice) = scope.slice() {
        let Some(mission) = scope.mission() else {
            return Err(StoreError::SliceNotFound);
        };
        let exists: bool = transaction.query_row(
            "SELECT EXISTS(SELECT 1 FROM slices WHERE id=?1 AND project_id=?2 AND mission_id=?3)",
            params![
                slice.to_string(),
                scope.project().to_string(),
                mission.to_string()
            ],
            |row| row.get(0),
        )?;
        if !exists {
            return Err(StoreError::SliceNotFound);
        }
    }
    Ok(())
}

pub(super) fn work_scope(transaction: &Transaction<'_>, task: TaskId) -> Result<Scope, StoreError> {
    let row: Option<(String, Option<String>, Option<String>)> = transaction
        .query_row(
            "SELECT project_id,mission_id,slice_id FROM tasks WHERE id=?1",
            [task.to_string()],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?;
    let Some((project, mission, slice)) = row else {
        return Err(StoreError::WorkNotFound);
    };
    Scope::new(
        parse_id(&project)?,
        mission.map(|value| parse_id(&value)).transpose()?,
        slice.map(|value| parse_id(&value)).transpose()?,
    )
    .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))
}

pub(super) fn validate_work_not_cancelled(
    transaction: &Transaction<'_>,
    task: TaskId,
) -> Result<(), StoreError> {
    let cancelled: bool = transaction.query_row(
        "SELECT EXISTS(SELECT 1 FROM tasks WHERE id=?1 AND cancellation_revision IS NOT NULL)",
        [task.to_string()],
        |row| row.get(0),
    )?;
    if cancelled {
        Err(StoreError::WorkAlreadyCancelled)
    } else {
        Ok(())
    }
}

pub(super) fn validate_evidence_obligation(
    transaction: &Transaction<'_>,
    task: TaskId,
    owner: SeatId,
) -> Result<(), StoreError> {
    let row: Option<(String, String, Option<String>)> = transaction
        .query_row(
            "SELECT owner,state,blocked_reason FROM tasks WHERE id=?1",
            [task.to_string()],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?;
    let Some((owner_text, state, blocked_reason)) = row else {
        return Err(StoreError::TaskNotFound);
    };
    if parse_id::<SeatId>(&owner_text)? != owner {
        return Err(StoreError::WrongOwner);
    }
    if state != "pending" {
        return Err(StoreError::TaskNotActive);
    }
    if blocked_reason.is_some() {
        return Err(StoreError::WorkBlocked);
    }
    Ok(())
}

pub(super) fn increment_work_revision(
    transaction: &Transaction<'_>,
    task: TaskId,
) -> Result<u64, StoreError> {
    transaction.execute(
        "UPDATE tasks SET revision=revision+1 WHERE id=?1",
        [task.to_string()],
    )?;
    let revision: i64 = transaction.query_row(
        "SELECT revision FROM tasks WHERE id=?1",
        [task.to_string()],
        |row| row.get(0),
    )?;
    u64::try_from(revision)
        .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))
}

pub(super) fn insert_work_evidence(
    transaction: &Transaction<'_>,
    task: TaskId,
    artifact: &ArtifactRef,
    actor: Actor,
) -> Result<(), StoreError> {
    let attached_at = Timestamp::now();
    let evidence_json: String = transaction.query_row(
        "SELECT evidence_json FROM tasks WHERE id=?1",
        [task.to_string()],
        |row| row.get(0),
    )?;
    let evidence: Vec<WorkEvidenceRecord> = serde_json::from_str(&evidence_json)?;
    if evidence.iter().any(|record| record.artifact == *artifact) {
        return Err(StoreError::WorkEvidenceMismatch);
    }
    let evidence = serde_json::json!({
        "task": task,
        "artifact": artifact,
        "actor": actor,
        "attached_at": attached_at,
    });
    let updated = transaction.execute(
        "UPDATE tasks SET evidence_json=json_insert(evidence_json,'$[#]',json(?2)) WHERE id=?1",
        params![task.to_string(), serde_json::to_string(&evidence)?],
    )?;
    if updated != 1 {
        return Err(StoreError::MalformedRecord);
    }
    Ok(())
}

pub(super) fn parse_task_state(value: &str) -> Result<TaskState, StoreError> {
    match value {
        "pending" => Ok(TaskState::Pending),
        "completed" => Ok(TaskState::Completed),
        "cancelled" => Ok(TaskState::Cancelled),
        _ => Err(StoreError::MalformedRecord),
    }
}
