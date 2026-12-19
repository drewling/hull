use super::{
    MissionId, ProjectId, Scope, SliceId, StoreError, TaskId, TaskState, Timestamp,
    WorkCancellationRecord, WorkEvidenceRecord, WorkSnapshot, parse_id, parse_task_state,
    parse_timestamp, to_sql_conversion_error,
};
use rusqlite::{OptionalExtension, Transaction, params};

pub const MAX_WORK_EVIDENCE_BYTES: usize = 1024 * 1024;
pub(crate) const MAX_SNAPSHOT_OUTCOME_BYTES: usize = 64 * 1024;

type SnapshotHeaderRow = (
    String,
    String,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    i64,
    Option<String>,
    String,
    Option<String>,
);

struct SnapshotHeader {
    title: String,
    accepted_at: Option<Timestamp>,
    scope: Scope,
    outcome: Option<String>,
    done_condition: Option<String>,
    owner: Option<super::SeatId>,
    state: TaskState,
    blocked_reason: Option<String>,
    revision: i64,
}

pub(super) fn load(
    transaction: &Transaction<'_>,
    project: ProjectId,
    task: TaskId,
    limit: usize,
) -> Result<WorkSnapshot, StoreError> {
    let header = load_header(transaction, project, task)?;
    let evidence = load_evidence(transaction, task)?;
    if evidence.len() > limit {
        return Err(StoreError::Read(crate::ReadErrorKind::LimitExceeded));
    }
    let completion = load_completion(transaction, task, header.revision)?;
    let cancellation = load_cancellation(transaction, task)?;
    let input = load_input(transaction, project, task)?;

    Ok(WorkSnapshot {
        task,
        scope: header.scope,
        title: header.title,
        accepted_at: header.accepted_at,
        outcome: header.outcome,
        done_condition: header.done_condition,
        input,
        owner: header
            .owner
            .ok_or(StoreError::Work(crate::WorkErrorKind::TaskNotActive))?,
        state: header.state,
        blocked_reason: header.blocked_reason,
        evidence,
        completion,
        cancellation,
    })
}

fn load_header(
    transaction: &Transaction<'_>,
    project: ProjectId,
    task: TaskId,
) -> Result<SnapshotHeader, StoreError> {
    let row: Option<SnapshotHeaderRow> = transaction
            .query_row(
                "SELECT project_id,title,accepted_at,mission_id,slice_id,outcome,done_condition,revision,owner,state,blocked_reason FROM tasks WHERE id=?1",
                [task.to_string()],
                |row| Ok((row.get(0)?,row.get(1)?,row.get(2)?,row.get(3)?,row.get(4)?,row.get(5)?,row.get(6)?,row.get(7)?,row.get(8)?,row.get(9)?,row.get(10)?)),
            )
            .optional()?;
    let Some((
        project_text,
        title,
        accepted_at,
        mission_text,
        slice_text,
        outcome,
        done_condition,
        revision,
        owner,
        state,
        blocked_reason,
    )) = row
    else {
        return Err(StoreError::Work(crate::WorkErrorKind::NotFound));
    };
    if parse_id::<ProjectId>(&project_text)? != project {
        return Err(StoreError::Project(crate::ProjectErrorKind::NotFound));
    }
    let mission = mission_text
        .map(|value| parse_id::<MissionId>(&value))
        .transpose()?;
    let slice = slice_text
        .map(|value| parse_id::<SliceId>(&value))
        .transpose()?;
    let scope = Scope::new(project, mission, slice).map_err(|source| {
        StoreError::caused(
            StoreError::Persistence(crate::PersistenceError::MalformedRecord),
            source,
        )
    })?;

    Ok(SnapshotHeader {
        title,
        accepted_at: accepted_at
            .map(|value| parse_timestamp(&value))
            .transpose()?,
        scope,
        outcome,
        done_condition,
        owner: owner
            .map(|value| parse_id::<super::SeatId>(&value))
            .transpose()?,
        state: parse_task_state(&state).map_err(to_sql_conversion_error)?,
        blocked_reason,
        revision,
    })
}

pub(super) fn load_evidence(
    transaction: &Transaction<'_>,
    task: TaskId,
) -> Result<Vec<WorkEvidenceRecord>, StoreError> {
    let (_, evidence_json) = load_evidence_json(transaction, task)?;
    parse_evidence(task, &evidence_json)
}

pub(super) fn load_evidence_for_project(
    transaction: &Transaction<'_>,
    project: ProjectId,
    task: TaskId,
) -> Result<Vec<WorkEvidenceRecord>, StoreError> {
    let (stored_project, evidence_json) = load_evidence_json(transaction, task)?;
    if stored_project != project {
        return Err(StoreError::Project(crate::ProjectErrorKind::NotFound));
    }
    parse_evidence(task, &evidence_json)
}

fn load_evidence_json(
    transaction: &Transaction<'_>,
    task: TaskId,
) -> Result<(ProjectId, String), StoreError> {
    let evidence_byte_limit = i64::try_from(MAX_WORK_EVIDENCE_BYTES).map_err(|source| {
        StoreError::caused(
            StoreError::Read(crate::ReadErrorKind::LimitExceeded),
            source,
        )
    })?;
    let (project, evidence_json): (String, Option<String>) = transaction.query_row(
        "SELECT project_id,CASE WHEN octet_length(evidence_json)<=?2 THEN evidence_json END
         FROM tasks WHERE id=?1",
        params![task.to_string(), evidence_byte_limit],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    let evidence_json =
        evidence_json.ok_or(StoreError::Read(crate::ReadErrorKind::LimitExceeded))?;
    Ok((parse_id(&project)?, evidence_json))
}

fn parse_evidence(
    _task: TaskId,
    evidence_json: &str,
) -> Result<Vec<WorkEvidenceRecord>, StoreError> {
    let evidence: Vec<WorkEvidenceRecord> = serde_json::from_str(evidence_json)?;
    Ok(evidence)
}

pub(super) fn evidence_artifacts(
    task: TaskId,
    records: Vec<WorkEvidenceRecord>,
) -> Result<Vec<hull_core::ArtifactRef>, StoreError> {
    let mut evidence = Vec::new();
    for record in records.into_iter().filter(|record| record.task == task) {
        let encoded = serde_json::to_string(&record.artifact)?;
        if encoded.len() > MAX_WORK_EVIDENCE_BYTES {
            return Err(StoreError::Read(crate::ReadErrorKind::LimitExceeded));
        }
        evidence.push((encoded, record.artifact));
    }
    evidence.sort_by(|left, right| left.0.cmp(&right.0));
    Ok(evidence.into_iter().map(|(_, artifact)| artifact).collect())
}

fn load_completion(
    transaction: &Transaction<'_>,
    task: TaskId,
    current_revision: i64,
) -> Result<Option<hull_core::WorkOutcomeRecord>, StoreError> {
    type CompletionRow = (i64, String, String, String, String);
    let row: Option<CompletionRow> = transaction
        .query_row(
            "SELECT outcome_revision,outcome_result,outcome_actor_json,outcome_declared_at,outcome_source_task_id
             FROM tasks WHERE id=?1 AND outcome_revision IS NOT NULL",
            params![task.to_string()],
            |row| Ok((row.get(0)?,row.get(1)?,row.get(2)?,row.get(3)?,row.get(4)?)),
        )
        .optional()?;
    row.map(|(revision, result, actor, declared_at, item)| {
        let revision = u64::try_from(revision).map_err(|source| {
            StoreError::caused(
                StoreError::Persistence(crate::PersistenceError::MalformedRecord),
                source,
            )
        })?;
        let current = i64::try_from(revision).ok() == Some(current_revision);
        Ok(hull_core::WorkOutcomeRecord {
            revision,
            result,
            actor: serde_json::from_str(&actor)?,
            declared_at: parse_timestamp(&declared_at)?,
            source_task: parse_id(&item)?,
            evidence: crate::work_outcome::evidence_rows::read_page(
                transaction,
                task,
                hull_core::WorkOutcomeKind::Completion,
                0,
                usize::MAX,
            )?,
            current,
        })
    })
    .transpose()
}

pub(super) fn load_cancellation(
    transaction: &Transaction<'_>,
    task: TaskId,
) -> Result<Option<WorkCancellationRecord>, StoreError> {
    type CancellationRow = (i64, String, String, String, String, String, u32);
    let row: Option<CancellationRow> = transaction
        .query_row(
            "SELECT cancellation_revision,cancellation_reason,cancellation_actor_json,cancellation_declared_at,cancellation_source_task_id,cancellation_source_run_id,cancellation_source_attempt
             FROM tasks WHERE id=?1 AND cancellation_revision IS NOT NULL",
            params![task.to_string()],
            |row| Ok((row.get(0)?,row.get(1)?,row.get(2)?,row.get(3)?,row.get(4)?,row.get(5)?,row.get(6)?)),
        )
        .optional()?;
    row.map(
        |(revision, reason, actor, declared_at, item, run, attempt)| {
            let revision = u64::try_from(revision).map_err(|source| {
                StoreError::caused(
                    StoreError::Persistence(crate::PersistenceError::MalformedRecord),
                    source,
                )
            })?;
            Ok(WorkCancellationRecord {
                revision,
                reason,
                actor: serde_json::from_str(&actor)?,
                declared_at: parse_timestamp(&declared_at)?,
                source_task: parse_id(&item)?,
                source_run: parse_id(&run)?,
                source_attempt: hull_core::AttemptId::from_number(attempt).ok_or(
                    StoreError::Persistence(crate::PersistenceError::MalformedRecord),
                )?,
                evidence: crate::work_outcome::evidence_rows::read_page(
                    transaction,
                    task,
                    hull_core::WorkOutcomeKind::Cancellation,
                    0,
                    usize::MAX,
                )?,
                // Evidence attachment advances work revision but does not supersede cancellation.
                current: true,
            })
        },
    )
    .transpose()
}

fn load_input(
    transaction: &Transaction<'_>,
    project: ProjectId,
    task: TaskId,
) -> Result<Option<Vec<hull_core::Message>>, StoreError> {
    let input: Option<String> = transaction.query_row(
        "SELECT input_json FROM tasks WHERE id=?1 AND project_id=?2",
        params![task.to_string(), project.to_string()],
        |row| row.get(0),
    )?;
    input
        .map(|input| serde_json::from_str(&input).map_err(StoreError::from))
        .transpose()
}
