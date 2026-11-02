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
                "SELECT t.project_id,t.title,w.mission_id,w.slice_id,w.source_revision_json,w.outcome,w.done_condition,w.revision FROM work_intents w JOIN tasks t ON t.id=w.task_id WHERE w.task_id=?1",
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
        "SELECT q.id,q.owner,q.state,q.version,q.predecessor,q.successor,q.blocked_reason,q.handoff_context_json,p.owner FROM queue_items q LEFT JOIN queue_items p ON p.id=q.predecessor AND p.successor=q.id AND p.state='handed_off' WHERE q.task_id=?1 ORDER BY q.rowid LIMIT ?2",
    )?;
    let obligations = statement
        .query_map(params![task.to_string(), query_limit], |row| {
            let state: String = row.get(2)?;
            let version: i64 = row.get(3)?;
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                state,
                version,
                row.get::<_, Option<String>>(4)?,
                row.get::<_, Option<String>>(5)?,
                row.get::<_, Option<String>>(6)?,
                row.get::<_, Option<String>>(7)?,
                row.get::<_, Option<String>>(8)?,
            ))
        })?
        .map(|row| {
            let (
                id,
                owner,
                state,
                version,
                predecessor,
                successor,
                blocked_reason,
                handoff_json,
                from_owner,
            ) = row?;
            let parsed_id = parse_id(&id).map_err(to_sql_conversion_error)?;
            let parsed_owner = parse_id(&owner).map_err(to_sql_conversion_error)?;
            let parsed_predecessor = predecessor
                .map(|value| parse_id(&value).map_err(to_sql_conversion_error))
                .transpose()?;
            let handoff = decode_handoff_record(
                handoff_json,
                parsed_predecessor,
                from_owner,
                parsed_id,
                parsed_owner,
                task,
            )?;
            Ok(WorkObligationRecord {
                id: parsed_id,
                owner: parsed_owner,
                state: parse_queue_item_state(&state).map_err(to_sql_conversion_error)?,
                queue_version: u64::try_from(version).map_err(|source| {
                    rusqlite::Error::FromSqlConversionFailure(
                        3,
                        rusqlite::types::Type::Integer,
                        Box::new(source),
                    )
                })?,
                predecessor: parsed_predecessor,
                successor: successor
                    .map(|value| parse_id(&value).map_err(to_sql_conversion_error))
                    .transpose()?,
                blocked_reason,
                handoff,
            })
        })
        .collect::<Result<Vec<_>, rusqlite::Error>>()?;
    if obligations.len() > limit {
        return Err(StoreError::LimitExceeded);
    }
    Ok(obligations)
}

fn decode_handoff_record(
    json: Option<String>,
    predecessor: Option<super::QueueItemId>,
    from_owner: Option<String>,
    successor: super::QueueItemId,
    to_owner: super::SeatId,
    task: TaskId,
) -> Result<Option<super::WorkHandoffRecord>, rusqlite::Error> {
    json.map(|json| {
        let source = predecessor.ok_or_else(|| {
            rusqlite::Error::FromSqlConversionFailure(
                7,
                rusqlite::types::Type::Text,
                Box::new(std::io::Error::other("handoff context has no predecessor")),
            )
        })?;
        let from_owner = from_owner.ok_or_else(|| {
            rusqlite::Error::FromSqlConversionFailure(
                8,
                rusqlite::types::Type::Text,
                Box::new(std::io::Error::other(
                    "handoff predecessor owner is missing",
                )),
            )
        })?;
        let context: hull_core::WorkHandoffContext =
            serde_json::from_str(&json).map_err(|error| {
                rusqlite::Error::FromSqlConversionFailure(
                    7,
                    rusqlite::types::Type::Text,
                    Box::new(error),
                )
            })?;
        context.validate().map_err(|error| {
            rusqlite::Error::FromSqlConversionFailure(
                7,
                rusqlite::types::Type::Text,
                Box::new(error),
            )
        })?;
        Ok(super::WorkHandoffRecord {
            task,
            source,
            successor,
            from_owner: parse_id(&from_owner).map_err(to_sql_conversion_error)?,
            to_owner,
            context,
        })
    })
    .transpose()
}

fn load_evidence(
    transaction: &Transaction<'_>,
    task: TaskId,
    limit: usize,
) -> Result<Vec<WorkEvidenceRecord>, StoreError> {
    let query_limit = i64::try_from(limit.saturating_add(1))
        .map_err(|source| StoreError::caused(StoreError::LimitExceeded, source))?;
    let mut statement = transaction.prepare(
        "SELECT item_id,artifact_json,actor_json,attached_at FROM work_evidence WHERE task_id=?1 ORDER BY rowid LIMIT ?2",
    )?;
    statement
        .query_map(params![task.to_string(), query_limit], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
            ))
        })?
        .map(|row| {
            let (item, artifact, actor, attached_at) = row?;
            Ok(WorkEvidenceRecord {
                task,
                item: parse_id(&item).map_err(to_sql_conversion_error)?,
                artifact: serde_json::from_str(&artifact).map_err(|error| {
                    rusqlite::Error::FromSqlConversionFailure(
                        1,
                        rusqlite::types::Type::Text,
                        Box::new(error),
                    )
                })?,
                actor: serde_json::from_str(&actor).map_err(|error| {
                    rusqlite::Error::FromSqlConversionFailure(
                        2,
                        rusqlite::types::Type::Text,
                        Box::new(error),
                    )
                })?,
                attached_at: parse_timestamp(&attached_at).map_err(to_sql_conversion_error)?,
            })
        })
        .collect::<Result<Vec<_>, rusqlite::Error>>()
        .map_err(StoreError::from)
}

fn load_acceptance(
    transaction: &Transaction<'_>,
    task: TaskId,
) -> Result<Option<WorkAcceptanceRecord>, StoreError> {
    let row: Option<(i64, String, String, String, Option<i64>)> = transaction
        .query_row(
            "SELECT revision,actor_json,accepted_at,evidence_json,outcome_revision FROM work_acceptances WHERE task_id=?1",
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
    type CompletionRow = (i64, String, String, String, String, String, String, String);
    let row: Option<CompletionRow> = transaction
        .query_row(
            "SELECT revision,result,actor_json,declared_at,source_item_id,source_run_id,source_attempt_id,evidence_json FROM work_outcomes WHERE task_id=?1",
            [task.to_string()],
            |row| Ok((row.get(0)?,row.get(1)?,row.get(2)?,row.get(3)?,row.get(4)?,row.get(5)?,row.get(6)?,row.get(7)?)),
        )
        .optional()?;
    row.map(
        |(revision, result, actor, declared_at, item, run, attempt, evidence)| {
            let revision = u64::try_from(revision)
                .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?;
            let accepted =
                acceptance.is_some_and(|record| record.outcome_revision == Some(revision));
            let current = i64::try_from(revision).ok() == Some(current_revision) || accepted;
            Ok(super::project_work::WorkOutcomeRecord {
                revision,
                result,
                actor: serde_json::from_str(&actor)?,
                declared_at: parse_timestamp(&declared_at)?,
                source_item: parse_id(&item)?,
                source_run: parse_id(&run)?,
                source_attempt: parse_id(&attempt)?,
                evidence: serde_json::from_str(&evidence)?,
                current,
                accepted,
            })
        },
    )
    .transpose()
}

pub(super) fn load_cancellation(
    transaction: &Transaction<'_>,
    task: TaskId,
) -> Result<Option<WorkCancellationRecord>, StoreError> {
    type CancellationRow = (i64, String, String, String, String, String, String, String);
    let row: Option<CancellationRow> = transaction
        .query_row(
            "SELECT revision,reason,actor_json,declared_at,source_item_id,source_run_id,source_attempt_id,evidence_json FROM work_cancellations WHERE task_id=?1",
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
                source_attempt: parse_id(&attempt)?,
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
            "SELECT revision,artifact_json FROM work_execution_inputs WHERE task_id=?1 AND project_id=?2",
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
