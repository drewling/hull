use super::{
    MAX_WORK_OUTCOME_EVIDENCE_REFS, MAX_WORK_OUTCOME_PAYLOAD_BYTES, MissionId, ProjectId, Scope,
    SliceId, StoreError, TaskId, TaskState, Timestamp, WorkCancellationRecord, WorkEvidenceRecord,
    WorkSnapshot, current_cursor, parse_id, parse_task_state, parse_timestamp,
    to_sql_conversion_error,
};
use rusqlite::{OptionalExtension, Transaction, params};

pub(crate) const MAX_WORK_EVIDENCE_BYTES: usize = 1024 * 1024;

type SnapshotHeaderRow = (
    String,
    String,
    Option<String>,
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
    let evidence = load_evidence(transaction, task, limit)?;
    let completion = load_completion(transaction, task, header.revision)?;
    let cancellation = load_cancellation(transaction, task)?;
    let execution_input = load_execution_input(transaction, project, task)?;
    let cursor = current_cursor(transaction)?;

    Ok(WorkSnapshot {
        task,
        scope: header.scope,
        title: header.title,
        accepted_at: header.accepted_at,
        outcome: header.outcome,
        done_condition: header.done_condition,
        execution_input,
        owner: header.owner.ok_or(StoreError::TaskNotActive)?,
        state: header.state,
        blocked_reason: header.blocked_reason,
        evidence,
        completion,
        cancellation,
        cursor,
    })
}

fn load_header(
    transaction: &Transaction<'_>,
    project: ProjectId,
    task: TaskId,
) -> Result<SnapshotHeader, StoreError> {
    let row: Option<SnapshotHeaderRow> = transaction
            .query_row(
                "SELECT project_id,title,accepted_at,mission_id,slice_id,source_revision_json,outcome,done_condition,revision,owner,state,blocked_reason FROM tasks WHERE id=?1",
                [task.to_string()],
                |row| Ok((row.get(0)?,row.get(1)?,row.get(2)?,row.get(3)?,row.get(4)?,row.get(5)?,row.get(6)?,row.get(7)?,row.get(8)?,row.get(9)?,row.get(10)?,row.get(11)?)),
            )
            .optional()?;
    let Some((
        project_text,
        title,
        accepted_at,
        mission_text,
        slice_text,
        _source_revision,
        outcome,
        done_condition,
        revision,
        owner,
        state,
        blocked_reason,
    )) = row
    else {
        return Err(StoreError::WorkNotFound);
    };
    if parse_id::<ProjectId>(&project_text)? != project {
        return Err(StoreError::ProjectNotFound);
    }
    let mission = mission_text
        .map(|value| parse_id::<MissionId>(&value))
        .transpose()?;
    let slice = slice_text
        .map(|value| parse_id::<SliceId>(&value))
        .transpose()?;
    let scope = Scope::new(project, mission, slice)
        .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?;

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
    limit: usize,
) -> Result<Vec<WorkEvidenceRecord>, StoreError> {
    let evidence_byte_limit = i64::try_from(MAX_WORK_EVIDENCE_BYTES)
        .map_err(|source| StoreError::caused(StoreError::LimitExceeded, source))?;
    let evidence_count_limit = i64::try_from(limit)
        .map_err(|source| StoreError::caused(StoreError::LimitExceeded, source))?;
    let evidence_json: Option<String> = transaction.query_row(
        "SELECT CASE WHEN length(CAST(evidence_json AS BLOB))<=?2 THEN
                         CASE WHEN json_array_length(evidence_json)<=?3 THEN evidence_json END
                     END
         FROM tasks WHERE id=?1",
        params![task.to_string(), evidence_byte_limit, evidence_count_limit],
        |row| row.get(0),
    )?;
    let evidence_json = evidence_json.ok_or(StoreError::LimitExceeded)?;
    let evidence: Vec<WorkEvidenceRecord> = serde_json::from_str(&evidence_json)?;
    if evidence.len() > limit {
        return Err(StoreError::LimitExceeded);
    }
    Ok(evidence)
}

fn load_completion(
    transaction: &Transaction<'_>,
    task: TaskId,
    current_revision: i64,
) -> Result<Option<super::project_work::WorkOutcomeRecord>, StoreError> {
    type CompletionRow = (i64, String, String, String, String, Option<String>);
    let byte_limit = i64::try_from(MAX_WORK_OUTCOME_PAYLOAD_BYTES)
        .map_err(|source| StoreError::caused(StoreError::LimitExceeded, source))?;
    let count_limit = i64::try_from(MAX_WORK_OUTCOME_EVIDENCE_REFS)
        .map_err(|source| StoreError::caused(StoreError::LimitExceeded, source))?;
    let row: Option<CompletionRow> = transaction
        .query_row(
            "SELECT outcome_revision,outcome_result,outcome_actor_json,outcome_declared_at,outcome_source_task_id,
                    CASE WHEN length(CAST(outcome_evidence_json AS BLOB))<=?2 THEN
                        CASE WHEN json_array_length(outcome_evidence_json)<=?3 THEN outcome_evidence_json END
                    END FROM tasks WHERE id=?1 AND outcome_revision IS NOT NULL",
            params![task.to_string(), byte_limit, count_limit],
            |row| Ok((row.get(0)?,row.get(1)?,row.get(2)?,row.get(3)?,row.get(4)?,row.get(5)?)),
        )
        .optional()?;
    row.map(|(revision, result, actor, declared_at, item, evidence)| {
        let revision = u64::try_from(revision)
            .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?;
        let current = i64::try_from(revision).ok() == Some(current_revision);
        Ok(super::project_work::WorkOutcomeRecord {
            revision,
            result,
            actor: serde_json::from_str(&actor)?,
            declared_at: parse_timestamp(&declared_at)?,
            source_task: parse_id(&item)?,
            evidence: serde_json::from_str(&evidence.ok_or(StoreError::LimitExceeded)?)?,
            current,
        })
    })
    .transpose()
}

pub(super) fn load_cancellation(
    transaction: &Transaction<'_>,
    task: TaskId,
) -> Result<Option<WorkCancellationRecord>, StoreError> {
    type CancellationRow = (
        i64,
        String,
        String,
        String,
        String,
        String,
        u32,
        Option<String>,
    );
    let byte_limit = i64::try_from(MAX_WORK_OUTCOME_PAYLOAD_BYTES)
        .map_err(|source| StoreError::caused(StoreError::LimitExceeded, source))?;
    let count_limit = i64::try_from(MAX_WORK_OUTCOME_EVIDENCE_REFS)
        .map_err(|source| StoreError::caused(StoreError::LimitExceeded, source))?;
    let row: Option<CancellationRow> = transaction
        .query_row(
            "SELECT cancellation_revision,cancellation_reason,cancellation_actor_json,cancellation_declared_at,cancellation_source_task_id,cancellation_source_run_id,cancellation_source_attempt,
                    CASE WHEN length(CAST(cancellation_evidence_json AS BLOB))<=?2 THEN
                        CASE WHEN json_array_length(cancellation_evidence_json)<=?3 THEN cancellation_evidence_json END
                    END FROM tasks WHERE id=?1 AND cancellation_revision IS NOT NULL",
            params![task.to_string(), byte_limit, count_limit],
            |row| Ok((row.get(0)?,row.get(1)?,row.get(2)?,row.get(3)?,row.get(4)?,row.get(5)?,row.get(6)?,row.get(7)?)),
        )
        .optional()?;
    row.map(
        |(revision, reason, actor, declared_at, item, run, attempt, evidence)| {
            let revision = u64::try_from(revision)
                .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?;
            Ok(WorkCancellationRecord {
                revision,
                reason,
                actor: serde_json::from_str(&actor)?,
                declared_at: parse_timestamp(&declared_at)?,
                source_task: parse_id(&item)?,
                source_run: parse_id(&run)?,
                source_attempt: hull_core::AttemptId::from_number(attempt)
                    .ok_or(StoreError::MalformedRecord)?,
                evidence: serde_json::from_str(&evidence.ok_or(StoreError::LimitExceeded)?)?,
                // Evidence attachment advances work revision but does not supersede cancellation.
                current: true,
            })
        },
    )
    .transpose()
}

fn load_execution_input(
    transaction: &Transaction<'_>,
    project: ProjectId,
    task: TaskId,
) -> Result<Option<hull_core::WorkExecutionInputPin>, StoreError> {
    let row: Option<(i64, String)> = transaction
        .query_row(
            "SELECT execution_input_revision,execution_input_json FROM tasks WHERE id=?1 AND project_id=?2 AND execution_input_json IS NOT NULL",
            params![task.to_string(), project.to_string()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    row.map(|(revision, artifact)| {
        Ok(hull_core::WorkExecutionInputPin {
            revision: u64::try_from(revision)
                .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
            artifact: serde_json::from_str(&artifact)?,
        })
    })
    .transpose()
}
