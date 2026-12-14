use super::{
    ProjectId, Scope, SeatId, StoreError, TaskId, TaskState, parse_id, validate_project_exists,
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
        Err(StoreError::Team(crate::TeamErrorKind::SeatNotFound))
    }
}

pub(super) fn validate_active_project(
    transaction: &Transaction<'_>,
    project: ProjectId,
) -> Result<(), StoreError> {
    let active: bool = transaction.query_row(
        "SELECT EXISTS(SELECT 1 FROM projects WHERE id=?1 AND archived_at IS NULL)",
        [project.to_string()],
        |row| row.get(0),
    )?;
    if !active {
        return Err(StoreError::Project(crate::ProjectErrorKind::NotFound));
    }
    Ok(())
}

pub(super) fn validate_scope_parents(
    transaction: &Transaction<'_>,
    scope: &Scope,
) -> Result<(), StoreError> {
    validate_project_exists(transaction, scope.project())?;
    validate_scope_mission_and_slice(transaction, scope, false)
}

pub(super) fn validate_scope_mission_and_slice(
    transaction: &Transaction<'_>,
    scope: &Scope,
    include_retired: bool,
) -> Result<(), StoreError> {
    let Some(mission) = scope.mission() else {
        return Ok(());
    };
    let slice_matches: bool = transaction
        .query_row(
            "SELECT ?3 IS NULL OR EXISTS(
                 SELECT 1 FROM slices WHERE id=?3 AND project_id=?1 AND mission_id=?2 AND (?4 OR retired=0)
             ) FROM missions WHERE project_id=?1 AND id=?2 AND (?4 OR retired=0)",
            params![
                scope.project().to_string(),
                mission.to_string(),
                scope.slice().map(|id| id.to_string()),
                include_retired,
            ],
            |row| row.get(0),
        )
        .optional()?
        .ok_or(StoreError::Work(crate::WorkErrorKind::MissionNotFound))?;
    if !slice_matches {
        return Err(StoreError::Work(crate::WorkErrorKind::SliceNotFound));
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
        return Err(StoreError::Work(crate::WorkErrorKind::NotFound));
    };
    Scope::new(
        parse_id(&project)?,
        mission.map(|value| parse_id(&value)).transpose()?,
        slice.map(|value| parse_id(&value)).transpose()?,
    )
    .map_err(|source| {
        StoreError::caused(
            StoreError::Persistence(crate::PersistenceError::MalformedRecord),
            source,
        )
    })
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
        Err(StoreError::Command(crate::CommandErrorKind::Conflict(
            "work already has a cancellation declaration",
        )))
    } else {
        Ok(())
    }
}

pub(super) fn validate_evidence_obligation(
    transaction: &Transaction<'_>,
    task: TaskId,
    owner: SeatId,
) -> Result<(bool, bool), StoreError> {
    let row: Option<(String, String, Option<String>, bool, bool)> = transaction
        .query_row(
            "SELECT owner,state,blocked_reason,outcome_revision IS NOT NULL,cancellation_revision IS NOT NULL FROM tasks WHERE id=?1",
            [task.to_string()],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?)),
        )
        .optional()?;
    let Some((owner_text, state, blocked_reason, completed, cancelled)) = row else {
        return Err(StoreError::Work(crate::WorkErrorKind::TaskNotFound));
    };
    if parse_id::<SeatId>(&owner_text)? != owner {
        return Err(StoreError::Work(crate::WorkErrorKind::WrongOwner));
    }
    if state != "pending" {
        return Err(StoreError::Work(crate::WorkErrorKind::TaskNotActive));
    }
    if blocked_reason.is_some() {
        return Err(StoreError::Work(crate::WorkErrorKind::Blocked));
    }
    Ok((completed, cancelled))
}

pub(super) fn increment_work_revision(
    transaction: &Transaction<'_>,
    task: TaskId,
) -> Result<u64, StoreError> {
    let revision: i64 = transaction.query_row(
        "UPDATE tasks SET revision=revision+1 WHERE id=?1 RETURNING revision",
        [task.to_string()],
        |row| row.get(0),
    )?;
    u64::try_from(revision).map_err(|source| {
        StoreError::caused(
            StoreError::Persistence(crate::PersistenceError::MalformedRecord),
            source,
        )
    })
}

pub(super) fn parse_task_state(value: &str) -> Result<TaskState, StoreError> {
    match value {
        "pending" => Ok(TaskState::Pending),
        "completed" => Ok(TaskState::Completed),
        "cancelled" => Ok(TaskState::Cancelled),
        _ => Err(StoreError::Persistence(
            crate::PersistenceError::MalformedRecord,
        )),
    }
}

/// Stores verified final evidence in the same transaction as its outcome.
pub(super) fn persist_work_evidence(
    transaction: &Transaction<'_>,
    task: TaskId,
    owner: SeatId,
    evidence: &[super::ArtifactRef],
) -> Result<(), StoreError> {
    if !hull_core::json_size::serialized_json_fits(
        evidence,
        super::work_snapshot::MAX_WORK_EVIDENCE_BYTES,
    )? {
        return Err(StoreError::Read(crate::ReadErrorKind::LimitExceeded));
    }
    let mut records = super::work_snapshot::load_evidence(transaction, task)?;
    for artifact in evidence {
        if records.iter().any(|record| record.artifact == *artifact) {
            return Err(StoreError::Work(crate::WorkErrorKind::EvidenceMismatch));
        }
        records.push(super::WorkEvidenceRecord {
            task,
            artifact: artifact.clone(),
            actor: super::Actor::Seat(owner),
            attached_at: super::Timestamp::now(),
        });
    }
    if !hull_core::json_size::serialized_json_fits(
        &records,
        super::work_snapshot::MAX_WORK_EVIDENCE_BYTES,
    )? {
        return Err(StoreError::Read(crate::ReadErrorKind::LimitExceeded));
    }
    let encoded = serde_json::to_string(&records)?;
    transaction.execute(
        "UPDATE tasks SET evidence_json=?2 WHERE id=?1",
        params![task.to_string(), encoded],
    )?;
    Ok(())
}
