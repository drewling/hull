use super::{
    MissionId, ProjectId, Scope, SliceId, StoreError, TaskId, WorkAcceptanceRecord,
    WorkCancellationRecord, WorkEvidenceRecord, WorkObligationRecord, WorkSnapshot, current_cursor,
    parse_id, parse_queue_item_state, parse_timestamp, to_sql_conversion_error,
};
use rusqlite::{OptionalExtension, Transaction, params};

type SnapshotHeaderRow = (
    String,
    String,
    Option<String>,
    Option<String>,
    Option<String>,
    String,
    String,
    i64,
);

struct SnapshotHeader {
    title: String,
    scope: Scope,
    outcome: String,
    done_condition: String,
    revision: i64,
}

pub(super) fn load(
    transaction: &Transaction<'_>,
    project: ProjectId,
    task: TaskId,
    limit: usize,
) -> Result<WorkSnapshot, StoreError> {
    let header = load_header(transaction, project, task)?;
    let obligations = load_obligations(transaction, task, limit)?;
    let evidence = load_evidence(transaction, task, limit)?;
    if obligations.len() + evidence.len() > limit {
        return Err(StoreError::LimitExceeded);
    }
    let acceptance = load_acceptance(transaction, task)?;
    let completion = load_completion(transaction, task, header.revision, acceptance.as_ref())?;
    let cancellation = load_cancellation(transaction, task)?;
    let execution_input = load_execution_input(transaction, project, task)?;
    let cursor = current_cursor(transaction)?;

    Ok(WorkSnapshot {
        task,
        scope: header.scope,
        title: header.title,
        outcome: header.outcome,
        done_condition: header.done_condition,
        revision: u64::try_from(header.revision)
            .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
        execution_input,
        obligations,
        evidence,
        completion,
        cancellation,
        acceptance,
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
                "SELECT project_id,title,mission_id,slice_id,source_revision_json,outcome,done_condition,revision FROM tasks WHERE id=?1 AND outcome IS NOT NULL",
                [task.to_string()],
                |row| Ok((row.get(0)?,row.get(1)?,row.get(2)?,row.get(3)?,row.get(4)?,row.get(5)?,row.get(6)?,row.get(7)?)),
            )
            .optional()?;
    let Some((
        project_text,
        title,
        mission_text,
        slice_text,
        _source_revision,
        outcome,
        done_condition,
        revision,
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
        scope,
        outcome,
        done_condition,
        revision,
    })
}

fn load_obligations(
    transaction: &Transaction<'_>,
    task: TaskId,
    limit: usize,
) -> Result<Vec<WorkObligationRecord>, StoreError> {
    let query_limit = i64::try_from(limit.saturating_add(1))
        .map_err(|source| StoreError::caused(StoreError::LimitExceeded, source))?;
    let mut statement = transaction.prepare(
        "SELECT item_id,owner,state,version,blocked_reason FROM tasks WHERE id=?1 AND item_id IS NOT NULL LIMIT ?2",
    )?;
    let obligations = statement
        .query_map(params![task.to_string(), query_limit], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, i64>(3)?,
                row.get::<_, Option<String>>(4)?,
            ))
        })?
        .map(|row| {
            let (id, owner, state, version, blocked_reason) = row?;
            Ok(WorkObligationRecord {
                id: parse_id(&id).map_err(to_sql_conversion_error)?,
                owner: parse_id(&owner).map_err(to_sql_conversion_error)?,
                state: parse_queue_item_state(&state).map_err(to_sql_conversion_error)?,
                queue_version: u64::try_from(version).map_err(|source| {
                    rusqlite::Error::FromSqlConversionFailure(
                        3,
                        rusqlite::types::Type::Integer,
                        Box::new(source),
                    )
                })?,
                blocked_reason,
            })
        })
        .collect::<Result<Vec<_>, rusqlite::Error>>()?;
    if obligations.len() > limit {
        return Err(StoreError::LimitExceeded);
    }
    Ok(obligations)
}

fn load_evidence(
    transaction: &Transaction<'_>,
    task: TaskId,
    limit: usize,
) -> Result<Vec<WorkEvidenceRecord>, StoreError> {
    let evidence_json: String = transaction.query_row(
        "SELECT evidence_json FROM tasks WHERE id=?1",
        [task.to_string()],
        |row| row.get(0),
    )?;
    let evidence: Vec<WorkEvidenceRecord> = serde_json::from_str(&evidence_json)?;
    if evidence.len() > limit {
        return Err(StoreError::LimitExceeded);
    }
    Ok(evidence)
}

fn load_acceptance(
    transaction: &Transaction<'_>,
    task: TaskId,
) -> Result<Option<WorkAcceptanceRecord>, StoreError> {
    let row: Option<(i64, String, String, String, Option<i64>)> = transaction
        .query_row(
            "SELECT acceptance_revision,acceptance_actor_json,accepted_at,acceptance_evidence_json,acceptance_outcome_revision FROM tasks WHERE id=?1 AND acceptance_revision IS NOT NULL",
            [task.to_string()],
            |row| Ok((row.get(0)?,row.get(1)?,row.get(2)?,row.get(3)?,row.get(4)?)),
        )
        .optional()?;
    row.map(
        |(revision, actor, accepted_at, evidence, outcome_revision)| {
            Ok(WorkAcceptanceRecord {
                revision: u64::try_from(revision)
                    .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
                actor: serde_json::from_str(&actor)?,
                accepted_at: parse_timestamp(&accepted_at)?,
                evidence: serde_json::from_str(&evidence)?,
                outcome_revision: outcome_revision
                    .map(|value| {
                        u64::try_from(value).map_err(|source| {
                            StoreError::caused(StoreError::MalformedRecord, source)
                        })
                    })
                    .transpose()?,
            })
        },
    )
    .transpose()
}

fn load_completion(
    transaction: &Transaction<'_>,
    task: TaskId,
    current_revision: i64,
    acceptance: Option<&WorkAcceptanceRecord>,
) -> Result<Option<super::project_work::WorkOutcomeRecord>, StoreError> {
    type CompletionRow = (i64, String, String, String, String, String);
    let row: Option<CompletionRow> = transaction
        .query_row(
            "SELECT outcome_revision,outcome_result,outcome_actor_json,outcome_declared_at,outcome_source_item_id,outcome_evidence_json FROM tasks WHERE id=?1 AND outcome_revision IS NOT NULL",
            [task.to_string()],
            |row| Ok((row.get(0)?,row.get(1)?,row.get(2)?,row.get(3)?,row.get(4)?,row.get(5)?)),
        )
        .optional()?;
    row.map(|(revision, result, actor, declared_at, item, evidence)| {
        let revision = u64::try_from(revision)
            .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?;
        let accepted = acceptance.is_some_and(|record| record.outcome_revision == Some(revision));
        let current = i64::try_from(revision).ok() == Some(current_revision) || accepted;
        Ok(super::project_work::WorkOutcomeRecord {
            revision,
            result,
            actor: serde_json::from_str(&actor)?,
            declared_at: parse_timestamp(&declared_at)?,
            source_item: parse_id(&item)?,
            evidence: serde_json::from_str(&evidence)?,
            current,
            accepted,
        })
    })
    .transpose()
}

pub(super) fn load_cancellation(
    transaction: &Transaction<'_>,
    task: TaskId,
) -> Result<Option<WorkCancellationRecord>, StoreError> {
    type CancellationRow = (i64, String, String, String, String, String, u32, String);
    let row: Option<CancellationRow> = transaction
        .query_row(
            "SELECT cancellation_revision,cancellation_reason,cancellation_actor_json,cancellation_declared_at,cancellation_source_item_id,cancellation_source_run_id,cancellation_source_attempt,cancellation_evidence_json FROM tasks WHERE id=?1 AND cancellation_revision IS NOT NULL",
            [task.to_string()],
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
                source_item: parse_id(&item)?,
                source_run: parse_id(&run)?,
                source_attempt: hull_core::AttemptId::from_number(attempt)
                    .ok_or(StoreError::MalformedRecord)?,
                evidence: serde_json::from_str(&evidence)?,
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
