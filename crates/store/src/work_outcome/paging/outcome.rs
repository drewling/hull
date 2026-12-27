use crate::{ProjectId, StoreError, TaskId};
use hull_core::{
    ArtifactRef, WORK_OUTCOME_EVIDENCE_PAGE_SIZE, WORK_OUTCOME_TEXT_PAGE_BYTES,
    WorkEvidenceArtifactSelection, WorkOutcomeCursor, WorkOutcomeKind, WorkOutcomePage,
};
use rusqlite::{OptionalExtension, Transaction, params};

struct OutcomeHeader {
    project: String,
    row_id: i64,
    completion_revision: Option<i64>,
    completion_source_task: Option<String>,
    completion_text_bytes: Option<i64>,
    cancellation_revision: Option<i64>,
    cancellation_source_task: Option<String>,
    cancellation_text_bytes: Option<i64>,
}

struct Declaration {
    row_id: i64,
    kind: WorkOutcomeKind,
    revision: u64,
    source_task: TaskId,
    text_bytes: u64,
    evidence: Vec<ArtifactRef>,
    total_evidence: u64,
}

pub(super) fn load_page(
    transaction: &Transaction<'_>,
    project: ProjectId,
    task: TaskId,
    cursor: Option<&WorkOutcomeCursor>,
) -> Result<Option<WorkOutcomePage>, StoreError> {
    validate_cursor_scope(cursor, project, task)?;
    let header = load_header(transaction, task)?;
    if crate::parse_id::<ProjectId>(&header.project)? != project {
        return Err(StoreError::Project(crate::ProjectErrorKind::NotFound));
    }
    let Some((kind, revision)) = declaration_identity(&header)? else {
        return Ok(None);
    };
    validate_cursor_revision(cursor, kind, revision)?;
    let offset = cursor.map_or(0, |cursor| cursor.evidence_offset);
    let declaration = declaration_for(
        transaction,
        &header,
        kind,
        task,
        EvidencePage {
            offset,
            limit: WORK_OUTCOME_EVIDENCE_PAGE_SIZE,
        },
    )?;
    build_page(transaction, project, task, declaration, cursor).map(Some)
}

pub(super) fn selected_evidence_artifact(
    transaction: &Transaction<'_>,
    selection: WorkEvidenceArtifactSelection,
) -> Result<ArtifactRef, StoreError> {
    let header = load_header(transaction, selection.task)?;
    if crate::parse_id::<ProjectId>(&header.project)? != selection.project {
        return Err(StoreError::Project(crate::ProjectErrorKind::NotFound));
    }
    let Some((kind, revision)) = declaration_identity(&header)? else {
        return Err(StoreError::Work(crate::WorkErrorKind::EvidenceMismatch));
    };
    if revision != selection.outcome_revision {
        return Err(StoreError::Command(
            crate::CommandErrorKind::RevisionConflict,
        ));
    }
    let declaration = declaration_for(
        transaction,
        &header,
        kind,
        selection.task,
        EvidencePage {
            offset: selection.evidence_index,
            limit: 1,
        },
    )?;
    declaration
        .evidence
        .into_iter()
        .next()
        .ok_or(StoreError::Work(crate::WorkErrorKind::EvidenceMismatch))
}

fn build_page(
    transaction: &Transaction<'_>,
    project: ProjectId,
    task: TaskId,
    declaration: Declaration,
    cursor: Option<&WorkOutcomeCursor>,
) -> Result<WorkOutcomePage, StoreError> {
    let (text_offset, evidence_offset) = cursor_offsets(cursor, &declaration)?;
    let (text, text_length) = load_text_page(
        transaction,
        declaration.row_id,
        declaration.kind,
        text_offset,
        declaration.text_bytes,
    )?;
    let evidence = declaration.evidence;
    let total_evidence = declaration.total_evidence;
    let next_text_offset = text_offset
        .checked_add(text_length)
        .ok_or(StoreError::Read(crate::ReadErrorKind::InvalidCursor))?;
    let next_evidence_offset = evidence_offset
        .checked_add(
            u64::try_from(evidence.len())
                .map_err(|_| StoreError::Read(crate::ReadErrorKind::InvalidCursor))?,
        )
        .ok_or(StoreError::Read(crate::ReadErrorKind::InvalidCursor))?;
    let text_has_more = next_text_offset < declaration.text_bytes;
    let evidence_has_more = next_evidence_offset < total_evidence;
    let next_cursor = (text_has_more || evidence_has_more).then_some(WorkOutcomeCursor {
        project,
        task,
        kind: declaration.kind,
        outcome_revision: declaration.revision,
        text_offset: next_text_offset,
        evidence_offset: next_evidence_offset,
    });
    Ok(WorkOutcomePage {
        project,
        task,
        source_task: declaration.source_task,
        kind: declaration.kind,
        outcome_revision: declaration.revision,
        text,
        text_offset,
        total_text_bytes: declaration.text_bytes,
        text_has_more,
        evidence,
        evidence_offset,
        total_evidence,
        evidence_has_more,
        next_cursor,
    })
}

fn load_header(transaction: &Transaction<'_>, task: TaskId) -> Result<OutcomeHeader, StoreError> {
    transaction
        .query_row(
            "SELECT project_id,rowid,outcome_revision,outcome_source_task_id,
                    octet_length(outcome_result),
                    cancellation_revision,cancellation_source_task_id,
                    octet_length(cancellation_reason)
             FROM tasks WHERE id=?1",
            params![task.to_string()],
            |row| {
                Ok(OutcomeHeader {
                    project: row.get(0)?,
                    row_id: row.get(1)?,
                    completion_revision: row.get(2)?,
                    completion_source_task: row.get(3)?,
                    completion_text_bytes: row.get(4)?,
                    cancellation_revision: row.get(5)?,
                    cancellation_source_task: row.get(6)?,
                    cancellation_text_bytes: row.get(7)?,
                })
            },
        )
        .optional()?
        .ok_or(StoreError::Work(crate::WorkErrorKind::TaskNotFound))
}

fn declaration_identity(
    header: &OutcomeHeader,
) -> Result<Option<(WorkOutcomeKind, u64)>, StoreError> {
    let (kind, revision) = match (header.completion_revision, header.cancellation_revision) {
        (None, None) => return Ok(None),
        (revision @ Some(_), None) => (WorkOutcomeKind::Completion, revision),
        (None, revision @ Some(_)) => (WorkOutcomeKind::Cancellation, revision),
        (Some(_), Some(_)) => {
            return Err(StoreError::Persistence(
                crate::PersistenceError::MalformedRecord,
            ));
        }
    };
    Ok(Some((kind, nonnegative_count(revision)?)))
}

fn validate_cursor_revision(
    cursor: Option<&WorkOutcomeCursor>,
    kind: WorkOutcomeKind,
    revision: u64,
) -> Result<(), StoreError> {
    if cursor.is_some_and(|cursor| cursor.kind != kind || cursor.outcome_revision != revision) {
        return Err(StoreError::Command(
            crate::CommandErrorKind::RevisionConflict,
        ));
    }
    Ok(())
}

fn declaration_for(
    transaction: &Transaction<'_>,
    header: &OutcomeHeader,
    kind: WorkOutcomeKind,
    task: TaskId,
    page: EvidencePage,
) -> Result<Declaration, StoreError> {
    let (revision, source, text_bytes) = match kind {
        WorkOutcomeKind::Completion => (
            header.completion_revision,
            header.completion_source_task.as_deref(),
            header.completion_text_bytes,
        ),
        WorkOutcomeKind::Cancellation => (
            header.cancellation_revision,
            header.cancellation_source_task.as_deref(),
            header.cancellation_text_bytes,
        ),
    };
    let revision = nonnegative_count(revision)?;
    let source_task =
        source
            .map(crate::parse_id::<TaskId>)
            .transpose()?
            .ok_or(StoreError::Persistence(
                crate::PersistenceError::MalformedRecord,
            ))?;
    if source_task != task {
        return Err(StoreError::Persistence(
            crate::PersistenceError::MalformedRecord,
        ));
    }
    let text_bytes = nonnegative_count(text_bytes)?;
    let mut evidence = crate::work_snapshot::load_outcome_evidence(transaction, task)?;
    let total_evidence = u64::try_from(evidence.len()).map_err(|source| {
        StoreError::caused(
            StoreError::Read(crate::ReadErrorKind::LimitExceeded),
            source,
        )
    })?;
    evidence
        .drain(..usize::try_from(page.offset).map_or(evidence.len(), |n| n.min(evidence.len())));
    evidence.truncate(page.limit);
    Ok(Declaration {
        row_id: header.row_id,
        kind,
        revision,
        source_task,
        text_bytes,
        evidence,
        total_evidence,
    })
}

struct EvidencePage {
    offset: u64,
    limit: usize,
}

fn validate_cursor_scope(
    cursor: Option<&WorkOutcomeCursor>,
    project: ProjectId,
    task: TaskId,
) -> Result<(), StoreError> {
    if cursor.is_some_and(|cursor| cursor.project != project || cursor.task != task) {
        return Err(StoreError::Read(crate::ReadErrorKind::InvalidCursor));
    }
    Ok(())
}

fn cursor_offsets(
    cursor: Option<&WorkOutcomeCursor>,
    declaration: &Declaration,
) -> Result<(u64, u64), StoreError> {
    let Some(cursor) = cursor else {
        return Ok((0, 0));
    };
    let evidence_count = declaration.total_evidence;
    if cursor.text_offset > declaration.text_bytes
        || cursor.evidence_offset > evidence_count
        || (cursor.text_offset == declaration.text_bytes
            && cursor.evidence_offset == evidence_count)
        || (cursor.evidence_offset < evidence_count
            && cursor.evidence_offset % WORK_OUTCOME_EVIDENCE_PAGE_SIZE as u64 != 0)
    {
        return Err(StoreError::Read(crate::ReadErrorKind::InvalidCursor));
    }
    Ok((cursor.text_offset, cursor.evidence_offset))
}

fn load_text_page(
    transaction: &Transaction<'_>,
    row_id: i64,
    kind: WorkOutcomeKind,
    offset: u64,
    total_bytes: u64,
) -> Result<(String, u64), StoreError> {
    if offset == total_bytes {
        return Ok((String::new(), 0));
    }
    let start = usize::try_from(offset)
        .map_err(|_| StoreError::Read(crate::ReadErrorKind::InvalidCursor))?;
    let remaining = total_bytes
        .checked_sub(offset)
        .ok_or(StoreError::Read(crate::ReadErrorKind::InvalidCursor))?;
    let length =
        usize::try_from(remaining.min(WORK_OUTCOME_TEXT_PAGE_BYTES as u64)).map_err(|source| {
            StoreError::caused(
                StoreError::Read(crate::ReadErrorKind::LimitExceeded),
                source,
            )
        })?;
    let column = match kind {
        WorkOutcomeKind::Completion => "outcome_result",
        WorkOutcomeKind::Cancellation => "cancellation_reason",
    };
    let blob = transaction.blob_open(rusqlite::MAIN_DB, "tasks", column, row_id, true)?;
    let mut bytes = vec![0; length];
    blob.read_at_exact(&mut bytes, start)?;
    if bytes.is_empty() {
        return Err(StoreError::Persistence(
            crate::PersistenceError::MalformedRecord,
        ));
    }
    if bytes
        .first()
        .is_some_and(|byte| byte & 0b1100_0000 == 0b1000_0000)
    {
        return Err(StoreError::Read(crate::ReadErrorKind::InvalidCursor));
    }
    decode_text_page(&bytes, offset, total_bytes)
}

pub(crate) fn decode_text_page(
    bytes: &[u8],
    offset: u64,
    total_bytes: u64,
) -> Result<(String, u64), StoreError> {
    let bytes_length = u64::try_from(bytes.len()).map_err(|source| {
        StoreError::caused(
            StoreError::Persistence(crate::PersistenceError::MalformedRecord),
            source,
        )
    })?;
    let page_end = offset
        .checked_add(bytes_length)
        .ok_or(StoreError::Persistence(
            crate::PersistenceError::MalformedRecord,
        ))?;
    if page_end > total_bytes {
        return Err(StoreError::Persistence(
            crate::PersistenceError::MalformedRecord,
        ));
    }
    match std::str::from_utf8(bytes) {
        Ok(text) => Ok((text.to_owned(), bytes_length)),
        Err(error) if error.error_len().is_none() => {
            if page_end >= total_bytes {
                return Err(StoreError::Persistence(
                    crate::PersistenceError::MalformedRecord,
                ));
            }
            let valid = bytes
                .get(..error.valid_up_to())
                .ok_or(StoreError::Persistence(
                    crate::PersistenceError::MalformedRecord,
                ))?;
            let text = std::str::from_utf8(valid).map_err(|source| {
                StoreError::caused(
                    StoreError::Persistence(crate::PersistenceError::MalformedRecord),
                    source,
                )
            })?;
            let length = u64::try_from(valid.len()).map_err(|source| {
                StoreError::caused(
                    StoreError::Persistence(crate::PersistenceError::MalformedRecord),
                    source,
                )
            })?;
            if length == 0 {
                return Err(StoreError::Persistence(
                    crate::PersistenceError::MalformedRecord,
                ));
            }
            Ok((text.to_owned(), length))
        }
        Err(error) => Err(StoreError::caused(
            StoreError::Persistence(crate::PersistenceError::MalformedRecord),
            error,
        )),
    }
}

fn nonnegative_count(value: Option<i64>) -> Result<u64, StoreError> {
    value
        .and_then(|value| u64::try_from(value).ok())
        .ok_or(StoreError::Persistence(
            crate::PersistenceError::MalformedRecord,
        ))
}
