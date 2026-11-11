use super::{
    Actor, AggregateId, ArtifactRef, CommandId, DomainEvent, EventCursor, ProjectId, QueueItemId,
    QueueItemState, Scope, SeatId, StoreError, TaskId, Timestamp, append_event,
    next_aggregate_version, parse_id, timestamp_text, validate_project_exists,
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
            "SELECT project_id,mission_id,slice_id FROM tasks WHERE id=?1 AND outcome IS NOT NULL",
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

pub(super) fn validate_work_revision(
    transaction: &Transaction<'_>,
    task: TaskId,
    expected_revision: u64,
) -> Result<(), StoreError> {
    let revision: Option<i64> = transaction
        .query_row(
            "SELECT revision FROM tasks WHERE id=?1 AND outcome IS NOT NULL",
            [task.to_string()],
            |row| row.get(0),
        )
        .optional()?;
    let Some(revision) = revision else {
        return Err(StoreError::WorkNotFound);
    };
    let accepted: bool = transaction.query_row(
        "SELECT EXISTS(SELECT 1 FROM tasks WHERE id=?1 AND acceptance_revision IS NOT NULL)",
        [task.to_string()],
        |row| row.get(0),
    )?;
    if accepted {
        return Err(StoreError::WorkAlreadyAccepted);
    }
    if u64::try_from(revision)
        .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?
        != expected_revision
    {
        return Err(StoreError::RevisionConflict);
    }
    Ok(())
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
    item: QueueItemId,
    owner: SeatId,
) -> Result<(), StoreError> {
    let row: Option<(String, String, String, Option<String>)> = transaction
        .query_row(
            "SELECT id,owner,state,blocked_reason FROM tasks WHERE item_id=?1",
            [item.to_string()],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .optional()?;
    let Some((task_text, owner_text, state, blocked_reason)) = row else {
        return Err(StoreError::WorkObligationNotFound);
    };
    if parse_id::<TaskId>(&task_text)? != task {
        return Err(StoreError::WorkObligationNotFound);
    }
    if parse_id::<SeatId>(&owner_text)? != owner {
        return Err(StoreError::WrongOwner);
    }
    if state != "pending" {
        return Err(StoreError::QueueItemNotActive);
    }
    if blocked_reason.is_some() {
        return Err(StoreError::WorkBlocked);
    }
    Ok(())
}

pub(super) fn validate_unblocked_pending_obligation(
    transaction: &Transaction<'_>,
    task: TaskId,
    owner: SeatId,
) -> Result<(), StoreError> {
    let has_pending: bool = transaction.query_row(
        "SELECT EXISTS(SELECT 1 FROM tasks WHERE id=?1 AND owner=?2 AND state='pending')",
        params![task.to_string(), owner.to_string()],
        |row| row.get(0),
    )?;
    if !has_pending {
        return Err(StoreError::WrongOwner);
    }
    let is_blocked: bool = transaction.query_row(
        "SELECT EXISTS(SELECT 1 FROM tasks WHERE id=?1 AND state='pending' AND blocked_reason IS NOT NULL)",
        [task.to_string()],
        |row| row.get(0),
    )?;
    if is_blocked {
        return Err(StoreError::WorkBlocked);
    }
    Ok(())
}

pub(super) fn increment_work_revision(
    transaction: &Transaction<'_>,
    task: TaskId,
    expected_revision: u64,
) -> Result<u64, StoreError> {
    let revision = expected_revision
        .checked_add(1)
        .ok_or(StoreError::MalformedRecord)?;
    let changed = transaction.execute(
        "UPDATE tasks SET revision=?2 WHERE id=?1 AND revision=?3 AND outcome IS NOT NULL AND acceptance_revision IS NULL",
        params![
            task.to_string(),
            i64::try_from(revision).map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
            i64::try_from(expected_revision).map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?
        ],
    )?;
    if changed == 1 {
        Ok(revision)
    } else {
        Err(StoreError::RevisionConflict)
    }
}

pub(super) fn insert_work_evidence(
    transaction: &Transaction<'_>,
    scope: &Scope,
    command_id: CommandId,
    task: TaskId,
    item: QueueItemId,
    artifact: &ArtifactRef,
    actor: Actor,
) -> Result<EventCursor, StoreError> {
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
    let aggregate_version = next_aggregate_version(transaction, "task", &task.to_string())?;
    let cursor = append_event(
        transaction,
        scope,
        AggregateId::Task(task),
        aggregate_version,
        command_id,
        actor,
        DomainEvent::WorkEvidenceAttached {
            task,
            item,
            artifact: artifact.clone(),
        },
    )?;
    let evidence = serde_json::json!({
        "task": task,
        "item": item,
        "artifact": artifact,
        "actor": actor,
        "attached_at": attached_at,
        "event_cursor": cursor.get(),
    });
    let updated = transaction.execute(
        "UPDATE tasks SET evidence_json=json_insert(evidence_json,'$[#]',json(?2)) WHERE id=?1",
        params![task.to_string(), serde_json::to_string(&evidence)?],
    )?;
    if updated != 1 {
        return Err(StoreError::MalformedRecord);
    }
    Ok(cursor)
}

pub(super) fn load_work_artifacts(
    transaction: &Transaction<'_>,
    task: TaskId,
) -> Result<Vec<ArtifactRef>, StoreError> {
    let evidence_json: String = transaction.query_row(
        "SELECT evidence_json FROM tasks WHERE id=?1",
        [task.to_string()],
        |row| row.get(0),
    )?;
    let evidence: Vec<WorkEvidenceRecord> = serde_json::from_str(&evidence_json)?;
    Ok(evidence.into_iter().map(|record| record.artifact).collect())
}

pub(super) fn parse_queue_item_state(value: &str) -> Result<QueueItemState, StoreError> {
    match value {
        "pending" => Ok(QueueItemState::Pending),
        "completed" => Ok(QueueItemState::Completed),
        "cancelled" => Ok(QueueItemState::Cancelled),
        _ => Err(StoreError::MalformedRecord),
    }
}
