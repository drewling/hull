use crate::{StoreError, work_snapshot::MAX_WORK_EVIDENCE_BYTES};
use hull_core::{ArtifactRef, TaskId, WorkOutcomeKind};
use rusqlite::{Transaction, params};

fn kind_name(kind: WorkOutcomeKind) -> &'static str {
    match kind {
        WorkOutcomeKind::Completion => "completion",
        WorkOutcomeKind::Cancellation => "cancellation",
    }
}

// One row per reference, ordered by ordinal within the task's outcome or
// cancellation. Callers run this in the transaction that writes the declaration.
pub(super) fn insert(
    transaction: &Transaction<'_>,
    task: TaskId,
    kind: WorkOutcomeKind,
    evidence: &[ArtifactRef],
) -> Result<(), StoreError> {
    let mut statement = transaction.prepare(
        "INSERT INTO task_outcome_evidence(task_id,kind,ordinal,artifact_json) VALUES(?1,?2,?3,?4)",
    )?;
    for (ordinal, artifact) in evidence.iter().enumerate() {
        let json = serde_json::to_string(artifact)?;
        if json.len() > MAX_WORK_EVIDENCE_BYTES {
            return Err(StoreError::Read(crate::ReadErrorKind::LimitExceeded));
        }
        statement.execute(params![
            task.to_string(),
            kind_name(kind),
            i64::try_from(ordinal).map_err(|source| StoreError::caused(
                StoreError::Persistence(crate::PersistenceError::MalformedRecord),
                source
            ))?,
            json
        ])?;
    }
    Ok(())
}

pub(crate) fn count(
    transaction: &Transaction<'_>,
    task: TaskId,
    kind: WorkOutcomeKind,
) -> Result<u64, StoreError> {
    let count: i64 = transaction.query_row(
        "SELECT count(*) FROM task_outcome_evidence WHERE task_id=?1 AND kind=?2",
        params![task.to_string(), kind_name(kind)],
        |row| row.get(0),
    )?;
    u64::try_from(count)
        .map_err(|_| StoreError::Persistence(crate::PersistenceError::MalformedRecord))
}

pub(crate) fn read_page(
    transaction: &Transaction<'_>,
    task: TaskId,
    kind: WorkOutcomeKind,
    offset: u64,
    limit: usize,
) -> Result<Vec<ArtifactRef>, StoreError> {
    let offset = i64::try_from(offset).unwrap_or(i64::MAX);
    let limit = i64::try_from(limit).unwrap_or(i64::MAX);
    let mut statement = transaction.prepare(
        "SELECT artifact_json FROM task_outcome_evidence
         WHERE task_id=?1 AND kind=?2 AND ordinal>=?3 ORDER BY ordinal LIMIT ?4",
    )?;
    let rows = statement.query_map(
        params![task.to_string(), kind_name(kind), offset, limit],
        |row| row.get::<_, String>(0),
    )?;
    rows.map(|json: Result<String, rusqlite::Error>| {
        let json = json?;
        serde_json::from_str(&json).map_err(|source| {
            StoreError::caused(
                StoreError::Persistence(crate::PersistenceError::MalformedRecord),
                source,
            )
        })
    })
    .collect()
}
