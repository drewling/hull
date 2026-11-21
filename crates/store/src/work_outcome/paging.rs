use super::{MAX_WORK_OUTCOME_EVIDENCE_REFS, MAX_WORK_OUTCOME_PAYLOAD_BYTES, Store};
use crate::{
    ProjectId, StoreError, TaskId, cursor_signing::CursorKeyFile, validate_project_exists,
    validate_run_attempt_owner,
};
use hull_core::{
    ArtifactIntegrityCommitment, ArtifactRef, AttemptId, RunContext,
    WORK_EVIDENCE_ARTIFACT_CHUNK_SIZE_BYTES, WORK_OUTCOME_EVIDENCE_PAGE_SIZE,
    WORK_OUTCOME_TEXT_PAGE_BYTES, WorkEvidenceArtifactCursor, WorkEvidenceArtifactSelection,
    WorkEvidenceArtifactUnavailableReason, WorkOutcomeCursor, WorkOutcomeKind, WorkOutcomePage,
};
use rusqlite::{OptionalExtension, Transaction, TransactionBehavior, params};

const WORK_EVIDENCE_ARTIFACT_CURSOR_VERSION: u8 = 1;

#[derive(Clone, Debug, Eq, PartialEq)]
#[expect(
    clippy::large_enum_variant,
    reason = "Keep the authorized reference and cursor inline instead of allocating for every page."
)]
pub enum WorkEvidenceArtifactPageAuthorization {
    Page {
        artifact: ArtifactRef,
        byte_offset: u64,
        next_cursor: Option<WorkEvidenceArtifactCursor>,
    },
    Unavailable(WorkEvidenceArtifactUnavailableReason),
}

struct OutcomeHeader {
    project: String,
    completion_revision: Option<i64>,
    completion_source_task: Option<String>,
    completion_text_bytes: Option<i64>,
    completion_evidence_json: Option<String>,
    completion_evidence_bytes: Option<i64>,
    completion_flags: OutcomeFlags,
    cancellation_revision: Option<i64>,
    cancellation_source_task: Option<String>,
    cancellation_text_bytes: Option<i64>,
    cancellation_evidence_json: Option<String>,
    cancellation_evidence_bytes: Option<i64>,
    cancellation_flags: OutcomeFlags,
}

struct OutcomeFlags {
    has_fields: bool,
    is_complete: bool,
}

struct Declaration {
    kind: WorkOutcomeKind,
    revision: u64,
    source_task: TaskId,
    text_bytes: u64,
    evidence: Vec<ArtifactRef>,
}

impl Store {
    /// Reads a bounded page for a task in a project authorized for the user.
    ///
    /// Authorization is checked before task lookup and within the same read transaction as the
    /// declaration page. `None` means the existing task has no canonical outcome declaration.
    pub fn get_work_outcome_page_for_user(
        &self,
        authorized_projects: &[ProjectId],
        project: ProjectId,
        task: TaskId,
        cursor: Option<WorkOutcomeCursor>,
    ) -> Result<Option<WorkOutcomePage>, StoreError> {
        if !authorized_projects.contains(&project) {
            return Err(StoreError::WorkNotAuthorized);
        }
        self.with_connection(move |connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
            validate_project_exists(&transaction, project)?;
            let page = load_page(&transaction, project, task, cursor.as_ref())?;
            transaction.commit()?;
            Ok(page)
        })
    }

    /// Reads a bounded page for a task in the live run owner's project.
    ///
    /// The run, attempt and owner are revalidated on every page; the cursor is not authority.
    pub fn get_work_outcome_page_for_run_owner(
        &self,
        context: &RunContext,
        attempt: AttemptId,
        task: TaskId,
        cursor: Option<WorkOutcomeCursor>,
    ) -> Result<Option<WorkOutcomePage>, StoreError> {
        self.with_connection(move |connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
            let project =
                validate_run_attempt_owner(&transaction, context.run, attempt, context.owner)?;
            let page = load_page(&transaction, project, task, cursor.as_ref())?;
            transaction.commit()?;
            Ok(page)
        })
    }

    /// Authorizes one bounded artifact page for a user-selected canonical outcome reference.
    pub fn get_work_evidence_artifact_page_for_user(
        &self,
        authorized_projects: &[ProjectId],
        selection: WorkEvidenceArtifactSelection,
        cursor: Option<WorkEvidenceArtifactCursor>,
    ) -> Result<WorkEvidenceArtifactPageAuthorization, StoreError> {
        if !authorized_projects.contains(&selection.project) {
            return Err(StoreError::WorkNotAuthorized);
        }
        let key_file = self.inner.cursor_key_file.as_ref();
        self.with_connection(move |connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
            validate_project_exists(&transaction, selection.project)?;
            let artifact = selected_evidence_artifact(&transaction, selection)?;
            let page =
                authorize_evidence_artifact_page(selection, artifact, cursor.as_ref(), key_file)?;
            transaction.commit()?;
            Ok(page)
        })
    }
}

fn load_page(
    transaction: &Transaction<'_>,
    project: ProjectId,
    task: TaskId,
    cursor: Option<&WorkOutcomeCursor>,
) -> Result<Option<WorkOutcomePage>, StoreError> {
    validate_cursor_scope(cursor, project, task)?;
    let header = load_header(transaction, task)?;
    if crate::parse_id::<ProjectId>(&header.project)? != project {
        return Err(StoreError::ProjectNotFound);
    }
    let Some((kind, revision)) = declaration_identity(&header)? else {
        return Ok(None);
    };
    validate_cursor_revision(cursor, kind, revision)?;
    let declaration = declaration_for(&header, kind, task)?;
    build_page(transaction, project, task, &declaration, cursor).map(Some)
}

fn selected_evidence_artifact(
    transaction: &Transaction<'_>,
    selection: WorkEvidenceArtifactSelection,
) -> Result<ArtifactRef, StoreError> {
    let header = load_header(transaction, selection.task)?;
    if crate::parse_id::<ProjectId>(&header.project)? != selection.project {
        return Err(StoreError::ProjectNotFound);
    }
    let Some((kind, revision)) = declaration_identity(&header)? else {
        return Err(StoreError::WorkEvidenceMismatch);
    };
    if revision != selection.outcome_revision {
        return Err(StoreError::RevisionConflict);
    }
    let declaration = declaration_for(&header, kind, selection.task)?;
    let index =
        usize::try_from(selection.evidence_index).map_err(|_| StoreError::WorkEvidenceMismatch)?;
    declaration
        .evidence
        .get(index)
        .cloned()
        .ok_or(StoreError::WorkEvidenceMismatch)
}

fn authorize_evidence_artifact_page(
    selection: WorkEvidenceArtifactSelection,
    artifact: ArtifactRef,
    cursor: Option<&WorkEvidenceArtifactCursor>,
    key_file: Option<&CursorKeyFile>,
) -> Result<WorkEvidenceArtifactPageAuthorization, StoreError> {
    let Some(commitment) = artifact.integrity_commitment.as_ref() else {
        return Ok(WorkEvidenceArtifactPageAuthorization::Unavailable(
            WorkEvidenceArtifactUnavailableReason::LegacyWithoutCommitment,
        ));
    };
    if commitment.version != 1 {
        return Ok(WorkEvidenceArtifactPageAuthorization::Unavailable(
            WorkEvidenceArtifactUnavailableReason::UnsupportedCommitmentVersion,
        ));
    }
    if commitment.chunk_size_bytes != WORK_EVIDENCE_ARTIFACT_CHUNK_SIZE_BYTES {
        return Err(StoreError::MalformedRecord);
    }
    let byte_offset =
        validate_evidence_artifact_cursor(cursor, selection, &artifact, commitment, key_file)?;
    let remaining = commitment
        .total_bytes
        .checked_sub(byte_offset)
        .ok_or(StoreError::InvalidCursor)?;
    let next_offset = byte_offset
        .checked_add(u64::from(commitment.chunk_size_bytes).min(remaining))
        .ok_or(StoreError::MalformedRecord)?;
    let next_cursor = if next_offset < commitment.total_bytes {
        Some(next_evidence_artifact_cursor(
            selection,
            &artifact,
            commitment,
            next_offset,
            key_file.ok_or(StoreError::CursorSigningUnavailable)?,
        )?)
    } else {
        None
    };
    Ok(WorkEvidenceArtifactPageAuthorization::Page {
        artifact,
        byte_offset,
        next_cursor,
    })
}

fn validate_evidence_artifact_cursor(
    cursor: Option<&WorkEvidenceArtifactCursor>,
    selection: WorkEvidenceArtifactSelection,
    artifact: &ArtifactRef,
    commitment: &ArtifactIntegrityCommitment,
    key_file: Option<&CursorKeyFile>,
) -> Result<u64, StoreError> {
    let Some(cursor) = cursor else {
        return Ok(0);
    };
    let chunk_size = u64::from(commitment.chunk_size_bytes);
    if cursor.version != WORK_EVIDENCE_ARTIFACT_CURSOR_VERSION
        || cursor.selection != selection
        || cursor.artifact_content_hash != artifact.content_hash
        || cursor.merkle_root != commitment.merkle_root
        || cursor.byte_offset >= commitment.total_bytes
        || cursor.byte_offset % chunk_size != 0
    {
        return Err(StoreError::InvalidCursor);
    }
    let payload = unsigned_evidence_artifact_cursor_payload(cursor)?;
    key_file
        .ok_or(StoreError::CursorSigningUnavailable)?
        .verify_work_evidence_artifact(&payload, &cursor.mac)?;
    Ok(cursor.byte_offset)
}

fn next_evidence_artifact_cursor(
    selection: WorkEvidenceArtifactSelection,
    artifact: &ArtifactRef,
    commitment: &ArtifactIntegrityCommitment,
    byte_offset: u64,
    key_file: &CursorKeyFile,
) -> Result<WorkEvidenceArtifactCursor, StoreError> {
    let mut cursor = WorkEvidenceArtifactCursor {
        version: WORK_EVIDENCE_ARTIFACT_CURSOR_VERSION,
        selection,
        byte_offset,
        artifact_content_hash: artifact.content_hash.clone(),
        merkle_root: commitment.merkle_root.clone(),
        mac: String::new(),
    };
    let payload = unsigned_evidence_artifact_cursor_payload(&cursor)?;
    cursor.mac = key_file.sign_work_evidence_artifact(&payload)?;
    Ok(cursor)
}

fn unsigned_evidence_artifact_cursor_payload(
    cursor: &WorkEvidenceArtifactCursor,
) -> Result<Vec<u8>, StoreError> {
    let mut unsigned = cursor.clone();
    unsigned.mac.clear();
    Ok(serde_json::to_vec(&unsigned)?)
}

fn build_page(
    transaction: &Transaction<'_>,
    project: ProjectId,
    task: TaskId,
    declaration: &Declaration,
    cursor: Option<&WorkOutcomeCursor>,
) -> Result<WorkOutcomePage, StoreError> {
    let (text_offset, evidence_offset) = cursor_offsets(cursor, project, task, declaration)?;
    let (text, text_length) = load_text_page(
        transaction,
        task,
        declaration.kind,
        text_offset,
        declaration.text_bytes,
    )?;
    let (evidence, total_evidence) = load_evidence_page(declaration, evidence_offset)?;
    let next_text_offset = text_offset
        .checked_add(text_length)
        .ok_or(StoreError::InvalidCursor)?;
    let next_evidence_offset = evidence_offset
        .checked_add(u64::try_from(evidence.len()).map_err(|_| StoreError::InvalidCursor)?)
        .ok_or(StoreError::InvalidCursor)?;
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

fn load_evidence_page(
    declaration: &Declaration,
    offset: u64,
) -> Result<(Vec<ArtifactRef>, u64), StoreError> {
    let total = u64::try_from(declaration.evidence.len())
        .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?;
    let start = usize::try_from(offset).map_err(|_| StoreError::InvalidCursor)?;
    let end = start
        .saturating_add(WORK_OUTCOME_EVIDENCE_PAGE_SIZE)
        .min(declaration.evidence.len());
    let evidence = declaration
        .evidence
        .get(start..end)
        .ok_or(StoreError::InvalidCursor)?
        .to_vec();
    Ok((evidence, total))
}

fn load_header(transaction: &Transaction<'_>, task: TaskId) -> Result<OutcomeHeader, StoreError> {
    let evidence_limit = i64::try_from(MAX_WORK_OUTCOME_PAYLOAD_BYTES)
        .map_err(|source| StoreError::caused(StoreError::LimitExceeded, source))?;
    transaction
        .query_row(
            "SELECT project_id,outcome_revision,outcome_source_task_id,
                    CASE WHEN outcome_result IS NOT NULL THEN length(CAST(outcome_result AS BLOB)) END,
                    CASE WHEN length(CAST(outcome_evidence_json AS BLOB))<=?2 THEN outcome_evidence_json END,
                    CASE WHEN outcome_evidence_json IS NOT NULL THEN length(CAST(outcome_evidence_json AS BLOB)) END,
                    outcome_source_task_id IS NOT NULL OR outcome_result IS NOT NULL OR outcome_actor_json IS NOT NULL OR outcome_declared_at IS NOT NULL OR outcome_evidence_json IS NOT NULL,
                    outcome_source_task_id IS NOT NULL AND outcome_result IS NOT NULL AND outcome_actor_json IS NOT NULL AND outcome_declared_at IS NOT NULL AND outcome_evidence_json IS NOT NULL,
                    cancellation_revision,cancellation_source_task_id,
                    CASE WHEN cancellation_reason IS NOT NULL THEN length(CAST(cancellation_reason AS BLOB)) END,
                    CASE WHEN length(CAST(cancellation_evidence_json AS BLOB))<=?2 THEN cancellation_evidence_json END,
                    CASE WHEN cancellation_evidence_json IS NOT NULL THEN length(CAST(cancellation_evidence_json AS BLOB)) END,
                    cancellation_source_task_id IS NOT NULL OR cancellation_source_run_id IS NOT NULL OR cancellation_source_attempt IS NOT NULL OR cancellation_revision IS NOT NULL OR cancellation_reason IS NOT NULL OR cancellation_actor_json IS NOT NULL OR cancellation_declared_at IS NOT NULL OR cancellation_evidence_json IS NOT NULL,
                    cancellation_revision IS NOT NULL AND cancellation_source_task_id IS NOT NULL AND cancellation_source_run_id IS NOT NULL AND cancellation_source_attempt IS NOT NULL AND cancellation_reason IS NOT NULL AND cancellation_actor_json IS NOT NULL AND cancellation_declared_at IS NOT NULL AND cancellation_evidence_json IS NOT NULL
             FROM tasks WHERE id=?1",
            params![task.to_string(), evidence_limit],
            |row| {
                Ok(OutcomeHeader {
                    project: row.get(0)?,
                    completion_revision: row.get(1)?,
                    completion_source_task: row.get(2)?,
                    completion_text_bytes: row.get(3)?,
                    completion_evidence_json: row.get(4)?,
                    completion_evidence_bytes: row.get(5)?,
                    completion_flags: OutcomeFlags {
                        has_fields: row.get(6)?,
                        is_complete: row.get(7)?,
                    },
                    cancellation_revision: row.get(8)?,
                    cancellation_source_task: row.get(9)?,
                    cancellation_text_bytes: row.get(10)?,
                    cancellation_evidence_json: row.get(11)?,
                    cancellation_evidence_bytes: row.get(12)?,
                    cancellation_flags: OutcomeFlags {
                        has_fields: row.get(13)?,
                        is_complete: row.get(14)?,
                    },
                })
            },
        )
        .optional()?
        .ok_or(StoreError::TaskNotFound)
}

fn declaration_identity(
    header: &OutcomeHeader,
) -> Result<Option<(WorkOutcomeKind, u64)>, StoreError> {
    let completion = header.completion_revision.is_some();
    let cancellation = header.cancellation_revision.is_some();
    if completion && cancellation {
        return Err(StoreError::MalformedRecord);
    }
    let (kind, revision) = match (completion, cancellation) {
        (false, false) => {
            if header.completion_flags.has_fields || header.cancellation_flags.has_fields {
                return Err(StoreError::MalformedRecord);
            }
            return Ok(None);
        }
        (true, false) if header.cancellation_flags.has_fields => {
            return Err(StoreError::MalformedRecord);
        }
        (true, false) => (WorkOutcomeKind::Completion, header.completion_revision),
        (false, true) if header.completion_flags.has_fields => {
            return Err(StoreError::MalformedRecord);
        }
        (false, true) => (WorkOutcomeKind::Cancellation, header.cancellation_revision),
        (true, true) => return Err(StoreError::MalformedRecord),
    };
    let revision = nonnegative_count(revision)?;
    if revision == 0 {
        return Err(StoreError::MalformedRecord);
    }
    Ok(Some((kind, revision)))
}

fn validate_cursor_revision(
    cursor: Option<&WorkOutcomeCursor>,
    kind: WorkOutcomeKind,
    revision: u64,
) -> Result<(), StoreError> {
    if cursor.is_some_and(|cursor| cursor.kind != kind || cursor.outcome_revision != revision) {
        return Err(StoreError::RevisionConflict);
    }
    Ok(())
}

fn declaration_for(
    header: &OutcomeHeader,
    kind: WorkOutcomeKind,
    task: TaskId,
) -> Result<Declaration, StoreError> {
    let (revision, source, text_bytes, evidence_json, evidence_bytes, complete) = match kind {
        WorkOutcomeKind::Completion => (
            header.completion_revision,
            header.completion_source_task.as_deref(),
            header.completion_text_bytes,
            header.completion_evidence_json.as_deref(),
            header.completion_evidence_bytes,
            header.completion_flags.is_complete,
        ),
        WorkOutcomeKind::Cancellation => (
            header.cancellation_revision,
            header.cancellation_source_task.as_deref(),
            header.cancellation_text_bytes,
            header.cancellation_evidence_json.as_deref(),
            header.cancellation_evidence_bytes,
            header.cancellation_flags.is_complete,
        ),
    };
    if !complete {
        return Err(StoreError::MalformedRecord);
    }
    let revision = nonnegative_count(revision)?;
    if revision == 0 {
        return Err(StoreError::MalformedRecord);
    }
    let source_task = source
        .map(crate::parse_id::<TaskId>)
        .transpose()?
        .ok_or(StoreError::MalformedRecord)?;
    if source_task != task {
        return Err(StoreError::MalformedRecord);
    }
    let text_bytes = nonnegative_count(text_bytes)?;
    let evidence_bytes = nonnegative_count(evidence_bytes)?;
    if evidence_bytes > MAX_WORK_OUTCOME_PAYLOAD_BYTES as u64 {
        return Err(StoreError::LimitExceeded);
    }
    let evidence_json = evidence_json.ok_or(StoreError::MalformedRecord)?;
    let evidence: Vec<ArtifactRef> = serde_json::from_str(evidence_json)
        .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?;
    if evidence.len() > MAX_WORK_OUTCOME_EVIDENCE_REFS {
        return Err(StoreError::LimitExceeded);
    }
    Ok(Declaration {
        kind,
        revision,
        source_task,
        text_bytes,
        evidence,
    })
}

fn validate_cursor_scope(
    cursor: Option<&WorkOutcomeCursor>,
    project: ProjectId,
    task: TaskId,
) -> Result<(), StoreError> {
    if cursor.is_some_and(|cursor| cursor.project != project || cursor.task != task) {
        return Err(StoreError::InvalidCursor);
    }
    Ok(())
}

fn cursor_offsets(
    cursor: Option<&WorkOutcomeCursor>,
    project: ProjectId,
    task: TaskId,
    declaration: &Declaration,
) -> Result<(u64, u64), StoreError> {
    let Some(cursor) = cursor else {
        return Ok((0, 0));
    };
    if cursor.kind != declaration.kind || cursor.outcome_revision != declaration.revision {
        return Err(StoreError::RevisionConflict);
    }
    if cursor.project != project || cursor.task != task {
        return Err(StoreError::InvalidCursor);
    }
    let evidence_count = u64::try_from(declaration.evidence.len())
        .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?;
    if cursor.text_offset > declaration.text_bytes
        || cursor.evidence_offset > evidence_count
        || (cursor.text_offset == declaration.text_bytes
            && cursor.evidence_offset == evidence_count)
        || (cursor.evidence_offset < evidence_count
            && cursor.evidence_offset % WORK_OUTCOME_EVIDENCE_PAGE_SIZE as u64 != 0)
    {
        return Err(StoreError::InvalidCursor);
    }
    Ok((cursor.text_offset, cursor.evidence_offset))
}

fn load_text_page(
    transaction: &Transaction<'_>,
    task: TaskId,
    kind: WorkOutcomeKind,
    offset: u64,
    total_bytes: u64,
) -> Result<(String, u64), StoreError> {
    if offset == total_bytes {
        return Ok((String::new(), 0));
    }
    let start = i64::try_from(offset)
        .ok()
        .and_then(|value| value.checked_add(1))
        .ok_or(StoreError::InvalidCursor)?;
    let limit = i64::try_from(WORK_OUTCOME_TEXT_PAGE_BYTES)
        .map_err(|source| StoreError::caused(StoreError::LimitExceeded, source))?;
    let sql = match kind {
        WorkOutcomeKind::Completion => {
            "SELECT substr(CAST(outcome_result AS BLOB),?2,?3),substr(CAST(outcome_result AS BLOB),?2,1) FROM tasks WHERE id=?1"
        }
        WorkOutcomeKind::Cancellation => {
            "SELECT substr(CAST(cancellation_reason AS BLOB),?2,?3),substr(CAST(cancellation_reason AS BLOB),?2,1) FROM tasks WHERE id=?1"
        }
    };
    let (bytes, first_byte): (Vec<u8>, Vec<u8>) =
        transaction.query_row(sql, params![task.to_string(), start, limit], |row| {
            Ok((row.get(0)?, row.get(1)?))
        })?;
    if bytes.is_empty() {
        return Err(StoreError::MalformedRecord);
    }
    if first_byte
        .first()
        .is_some_and(|byte| byte & 0b1100_0000 == 0b1000_0000)
    {
        return Err(StoreError::InvalidCursor);
    }
    decode_text_page(&bytes, offset, total_bytes)
}

fn decode_text_page(
    bytes: &[u8],
    offset: u64,
    total_bytes: u64,
) -> Result<(String, u64), StoreError> {
    let bytes_length = u64::try_from(bytes.len())
        .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?;
    let page_end = offset
        .checked_add(bytes_length)
        .ok_or(StoreError::MalformedRecord)?;
    if page_end > total_bytes {
        return Err(StoreError::MalformedRecord);
    }
    match std::str::from_utf8(bytes) {
        Ok(text) => Ok((text.to_owned(), bytes_length)),
        Err(error) if error.error_len().is_none() => {
            if page_end >= total_bytes {
                return Err(StoreError::MalformedRecord);
            }
            let valid = bytes
                .get(..error.valid_up_to())
                .ok_or(StoreError::MalformedRecord)?;
            let text = std::str::from_utf8(valid)
                .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?;
            let length = u64::try_from(valid.len())
                .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?;
            if length == 0 {
                return Err(StoreError::MalformedRecord);
            }
            Ok((text.to_owned(), length))
        }
        Err(error) => Err(StoreError::caused(StoreError::MalformedRecord, error)),
    }
}

fn nonnegative_count(value: Option<i64>) -> Result<u64, StoreError> {
    value
        .and_then(|value| u64::try_from(value).ok())
        .ok_or(StoreError::MalformedRecord)
}
