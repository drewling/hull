use crate::{RunRecord, StoreError, cursor_signing::CursorKeyFile, parse_id};
use hull_core::{AttemptId, MessageId, ProjectId, Role, RunId, RunState, SeatId, TaskId};
use rusqlite::{OptionalExtension, Transaction, params};
use serde::{Deserialize, Serialize};

mod cursor;
mod json;
pub use cursor::TaskResultCursor;
pub(super) use cursor::TaskResultScanCursor;
pub(super) use json::TaskTextStreamCursor;
use json::{
    TaskMessageMetadata, TaskMessageMetadataProgress, TaskMessageValidation,
    TaskMessageValidationSource, task_message_metadata_page, task_text_chunk,
};

const TASK_RESULT_MAX_RECORDS: usize = 100;
pub(super) const TASK_RESULT_MAX_BYTES: usize = 1_048_576;
const TASK_RESULT_TEXT_PAGE_BYTES: usize = 8192;

#[derive(Clone, Debug)]
pub enum TaskResultPageRequest {
    Start,
    Continue(TaskResultCursor),
}

#[derive(Clone, Debug)]
pub enum TaskResultPage {
    Scanning {
        run: RunRecord,
        cursor: TaskResultCursor,
    },
    Text {
        run: RunRecord,
        message: MessageId,
        text: String,
        next_cursor: Option<TaskResultCursor>,
    },
    NoResult {
        run: RunRecord,
    },
}

pub(super) fn sign_page_cursor(
    mut page: TaskResultPage,
    key_file: Option<&CursorKeyFile>,
) -> Result<TaskResultPage, StoreError> {
    let cursor = match &mut page {
        TaskResultPage::Scanning { cursor, .. } => Some(cursor),
        TaskResultPage::Text { next_cursor, .. } => next_cursor.as_mut(),
        TaskResultPage::NoResult { .. } => None,
    };
    if let Some(cursor) = cursor {
        cursor.sign(key_file.ok_or(StoreError::Read(
            crate::ReadErrorKind::CursorSigningUnavailable,
        ))?)?;
    }
    Ok(page)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct TaskResultScope {
    pub(crate) caller_run: RunId,
    pub(crate) caller_attempt: Option<AttemptId>,
    pub(crate) caller_owner: SeatId,
    pub(crate) project: ProjectId,
    pub(crate) task: TaskId,
    pub(crate) target_run: RunId,
    pub(crate) high_water_sequence: u64,
}

#[derive(Clone, Debug)]
pub(super) struct TaskTranscriptRow {
    pub(super) row_id: i64,
    pub(super) sequence: u64,
    pub(super) message: MessageId,
    pub(super) serialized_length: u64,
}

#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct TaskResultScanCandidate {
    pub(super) sequence: u64,
    pub(super) row_id: i64,
    pub(super) message: MessageId,
    pub(super) serialized_length: u64,
    pub(super) validation_checkpoint: String,
}

pub(super) fn task_transcript_row(
    transaction: &Transaction<'_>,
    run: RunId,
    sequence: u64,
) -> Result<Option<TaskTranscriptRow>, StoreError> {
    let sequence = i64::try_from(sequence)
        .map_err(|_| StoreError::Read(crate::ReadErrorKind::InvalidCursor))?;
    let raw: Option<(i64, String, i64, String)> = transaction
        .query_row(
            "SELECT id,message_id,octet_length(message_json),created_at
             FROM transcripts WHERE run_id=?1 AND sequence=?2",
            params![run.to_string(), sequence],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .optional()?;
    let Some((row_id, message, length, created_at)) = raw else {
        return Ok(None);
    };
    if row_id <= 0 || length < 0 {
        return Err(StoreError::Persistence(
            crate::PersistenceError::MalformedRecord,
        ));
    }
    crate::parse_timestamp(&created_at)?;
    Ok(Some(TaskTranscriptRow {
        row_id,
        sequence: u64::try_from(sequence)
            .map_err(|_| StoreError::Persistence(crate::PersistenceError::MalformedRecord))?,
        message: parse_id(&message)?,
        serialized_length: u64::try_from(length)
            .map_err(|_| StoreError::Persistence(crate::PersistenceError::MalformedRecord))?,
    }))
}

pub(super) fn task_high_water(
    transaction: &Transaction<'_>,
    run: RunId,
) -> Result<Option<u64>, StoreError> {
    let value: Option<i64> = transaction.query_row(
        "SELECT MAX(sequence) FROM transcripts WHERE run_id=?1",
        [run.to_string()],
        |row| row.get(0),
    )?;
    value
        .map(|sequence| {
            u64::try_from(sequence)
                .map_err(|_| StoreError::Persistence(crate::PersistenceError::MalformedRecord))
        })
        .transpose()
}

#[derive(Clone, Copy)]
pub(super) struct TaskResultIdentity {
    pub(super) caller_run: RunId,
    pub(super) caller_attempt: Option<AttemptId>,
    pub(super) caller_owner: SeatId,
    pub(super) project: ProjectId,
    pub(super) task: TaskId,
}

pub(super) struct TaskResultTextSource {
    pub(super) scope: TaskResultScope,
    pub(super) row: TaskTranscriptRow,
    pub(super) text_length: u64,
}

pub(super) fn validate_task_result_scope(
    identity: TaskResultIdentity,
    record: &RunRecord,
    scope: TaskResultScope,
    current_high_water: u64,
) -> Result<(), StoreError> {
    if scope.caller_run != identity.caller_run
        || scope.caller_attempt != identity.caller_attempt
        || scope.caller_owner != identity.caller_owner
        || scope.project != identity.project
        || scope.task != identity.task
        || scope.target_run != record.context.run
        || record.context.task() != Some(identity.task)
        || record.state != RunState::Completed
        || scope.high_water_sequence != current_high_water
    {
        return Err(StoreError::Read(crate::ReadErrorKind::InvalidCursor));
    }
    Ok(())
}

pub(super) fn task_result_text_page(
    transaction: &Transaction<'_>,
    run: &RunRecord,
    source: &TaskResultTextSource,
    offset: u64,
    stream: TaskTextStreamCursor,
) -> Result<TaskResultPage, StoreError> {
    if offset >= source.text_length {
        return Err(StoreError::Read(crate::ReadErrorKind::InvalidCursor));
    }
    let stream = if stream.in_text_string {
        stream
    } else {
        match find_next_text_page(transaction, source, offset, stream.raw_offset)? {
            TaskMessageMetadataProgress::Incomplete(state) => {
                return Ok(scanning_page(run, &text_search_cursor(source, &state)?));
            }
            TaskMessageMetadataProgress::TextFound(stream) => stream,
            TaskMessageMetadataProgress::End | TaskMessageMetadataProgress::Complete(_) => {
                return Err(StoreError::Persistence(
                    crate::PersistenceError::MalformedRecord,
                ));
            }
        }
    };
    let (text, next_stream) = task_text_chunk(
        transaction,
        source.row.row_id,
        source.row.serialized_length,
        stream,
        TASK_RESULT_TEXT_PAGE_BYTES,
    )?;
    if text.is_empty() {
        return Err(StoreError::Read(crate::ReadErrorKind::InvalidCursor));
    }
    let next_offset = offset
        .checked_add(
            u64::try_from(text.len())
                .map_err(|_| StoreError::Read(crate::ReadErrorKind::LimitExceeded))?,
        )
        .ok_or(StoreError::Read(crate::ReadErrorKind::LimitExceeded))?;
    let next_cursor = if next_offset < source.text_length {
        Some(TaskResultCursor::text(
            source.scope,
            &source.row,
            source.text_length,
            next_offset,
            next_stream,
        ))
    } else if next_offset == source.text_length {
        None
    } else {
        return Err(StoreError::Persistence(
            crate::PersistenceError::MalformedRecord,
        ));
    };
    Ok(TaskResultPage::Text {
        run: run.clone(),
        message: source.row.message,
        text,
        next_cursor,
    })
}

fn find_next_text_page(
    transaction: &Transaction<'_>,
    source: &TaskResultTextSource,
    text_offset: u64,
    after_block_offset: u64,
) -> Result<TaskMessageMetadataProgress, StoreError> {
    let validation = TaskMessageValidation::new_content_search(
        source.row.message,
        after_block_offset,
        source.text_length,
        text_offset,
    );
    task_message_metadata_page(
        transaction,
        TaskMessageValidationSource {
            row_id: source.row.row_id,
            message: source.row.message,
            serialized_length: source.row.serialized_length,
        },
        validation,
        TASK_RESULT_MAX_BYTES,
    )
    .and_then(|progress| {
        if text_offset >= source.text_length {
            Err(StoreError::Persistence(
                crate::PersistenceError::MalformedRecord,
            ))
        } else {
            Ok(progress)
        }
    })
}

fn text_search_cursor(
    source: &TaskResultTextSource,
    state: &TaskMessageValidation,
) -> Result<TaskResultScanCursor, StoreError> {
    if !state.searching_content
        || state.search_text_length != Some(source.text_length)
        || state
            .search_text_offset
            .is_none_or(|offset| offset >= source.text_length)
    {
        return Err(StoreError::Persistence(
            crate::PersistenceError::MalformedRecord,
        ));
    }
    Ok(TaskResultScanCursor {
        scope: source.scope,
        next_sequence: Some(source.row.sequence),
        candidate: Some(TaskResultScanCandidate {
            sequence: source.row.sequence,
            row_id: source.row.row_id,
            message: source.row.message,
            serialized_length: source.row.serialized_length,
            validation_checkpoint: serde_json::to_string(state)?,
        }),
    })
}

fn scanning_page(run: &RunRecord, cursor: &TaskResultScanCursor) -> TaskResultPage {
    TaskResultPage::Scanning {
        run: run.clone(),
        cursor: TaskResultCursor::scan(cursor),
    }
}

fn continue_text_search(
    transaction: &Transaction<'_>,
    run: &RunRecord,
    cursor: &mut TaskResultScanCursor,
    validation: TaskMessageValidation,
) -> Result<TaskResultPage, StoreError> {
    let sequence = cursor
        .next_sequence
        .ok_or(StoreError::Read(crate::ReadErrorKind::InvalidCursor))?;
    let candidate = cursor
        .candidate
        .clone()
        .ok_or(StoreError::Read(crate::ReadErrorKind::InvalidCursor))?;
    let Some(row) = task_transcript_row(transaction, cursor.scope.target_run, sequence)? else {
        return Err(StoreError::Read(crate::ReadErrorKind::InvalidCursor));
    };
    if candidate.sequence != sequence
        || candidate.row_id != row.row_id
        || candidate.message != row.message
        || candidate.serialized_length != row.serialized_length
        || !validation.searching_content
    {
        return Err(StoreError::Read(crate::ReadErrorKind::InvalidCursor));
    }
    let text_length = validation
        .search_text_length
        .ok_or(StoreError::Read(crate::ReadErrorKind::InvalidCursor))?;
    let text_offset = validation
        .search_text_offset
        .ok_or(StoreError::Read(crate::ReadErrorKind::InvalidCursor))?;
    if text_offset >= text_length {
        return Err(StoreError::Read(crate::ReadErrorKind::InvalidCursor));
    }
    match task_message_metadata_page(
        transaction,
        TaskMessageValidationSource {
            row_id: row.row_id,
            message: row.message,
            serialized_length: row.serialized_length,
        },
        validation,
        TASK_RESULT_MAX_BYTES,
    )? {
        TaskMessageMetadataProgress::Incomplete(validation) => {
            update_validation(cursor, &validation)?;
            Ok(scanning_page(run, cursor))
        }
        TaskMessageMetadataProgress::TextFound(stream) => {
            cursor.candidate = None;
            task_result_text_page(
                transaction,
                run,
                &TaskResultTextSource {
                    scope: cursor.scope,
                    row,
                    text_length,
                },
                text_offset,
                stream,
            )
        }
        TaskMessageMetadataProgress::End | TaskMessageMetadataProgress::Complete(_) => Err(
            StoreError::Persistence(crate::PersistenceError::MalformedRecord),
        ),
    }
}

pub(super) fn task_result_scan_page(
    transaction: &Transaction<'_>,
    run: &RunRecord,
    cursor: &mut TaskResultScanCursor,
) -> Result<TaskResultPage, StoreError> {
    if cursor.candidate.is_some() {
        let validation = current_validation(cursor)?;
        if validation.searching_content {
            return continue_text_search(transaction, run, cursor, validation);
        }
        if cursor.next_sequence.is_none() {
            return Err(StoreError::Read(crate::ReadErrorKind::InvalidCursor));
        }
    }
    let mut budget = TaskResultScanBudget::default();
    while let Some(sequence) = cursor.next_sequence {
        if scan_budget_exhausted(cursor, &budget) {
            return Ok(scanning_page(run, cursor));
        }
        match scan_next_row(transaction, cursor, sequence, &budget)? {
            TaskResultScanRow::Defer => return Ok(scanning_page(run, cursor)),
            TaskResultScanRow::NoResult => {
                return Ok(TaskResultPage::NoResult { run: run.clone() });
            }
            TaskResultScanRow::Complete(scanned) => {
                if let Some(page) =
                    finish_scanned_row(transaction, run, cursor, scanned, &mut budget)?
                {
                    return Ok(page);
                }
            }
        }
    }
    Ok(TaskResultPage::NoResult { run: run.clone() })
}

#[derive(Default)]
struct TaskResultScanBudget {
    records: usize,
    bytes: u64,
}

enum TaskResultScanRow {
    Defer,
    NoResult,
    Complete(ScannedTaskResultRow),
}

struct ScannedTaskResultRow {
    row: TaskTranscriptRow,
    oversized: bool,
    metadata: TaskMessageMetadata,
}

fn scan_budget_exhausted(cursor: &TaskResultScanCursor, budget: &TaskResultScanBudget) -> bool {
    cursor.candidate.is_none()
        && (budget.records >= TASK_RESULT_MAX_RECORDS
            || budget.bytes >= TASK_RESULT_MAX_BYTES as u64)
}

fn scan_next_row(
    transaction: &Transaction<'_>,
    cursor: &mut TaskResultScanCursor,
    sequence: u64,
    budget: &TaskResultScanBudget,
) -> Result<TaskResultScanRow, StoreError> {
    let Some(row) = task_transcript_row(transaction, cursor.scope.target_run, sequence)? else {
        return missing_scan_row(cursor, sequence);
    };
    let oversized = row.serialized_length > TASK_RESULT_MAX_BYTES as u64;
    if !prepare_validation(cursor, &row, sequence, budget)? {
        return Ok(TaskResultScanRow::Defer);
    }
    let validation = current_validation(cursor)?;
    let source = TaskMessageValidationSource {
        row_id: row.row_id,
        message: row.message,
        serialized_length: row.serialized_length,
    };
    match task_message_metadata_page(transaction, source, validation, TASK_RESULT_MAX_BYTES)? {
        TaskMessageMetadataProgress::Incomplete(validation) => {
            update_validation(cursor, &validation)?;
            Ok(TaskResultScanRow::Defer)
        }
        TaskMessageMetadataProgress::Complete(metadata) => {
            cursor.candidate = None;
            Ok(TaskResultScanRow::Complete(ScannedTaskResultRow {
                row,
                oversized,
                metadata,
            }))
        }
        TaskMessageMetadataProgress::TextFound(_) | TaskMessageMetadataProgress::End => Err(
            StoreError::Persistence(crate::PersistenceError::MalformedRecord),
        ),
    }
}

fn missing_scan_row(
    cursor: &TaskResultScanCursor,
    sequence: u64,
) -> Result<TaskResultScanRow, StoreError> {
    if cursor.candidate.is_some() {
        Err(StoreError::Read(crate::ReadErrorKind::InvalidCursor))
    } else if sequence == 0 {
        Ok(TaskResultScanRow::NoResult)
    } else {
        Err(StoreError::Read(crate::ReadErrorKind::TranscriptGap))
    }
}

fn prepare_validation(
    cursor: &mut TaskResultScanCursor,
    row: &TaskTranscriptRow,
    sequence: u64,
    budget: &TaskResultScanBudget,
) -> Result<bool, StoreError> {
    if let Some(candidate) = &cursor.candidate {
        return if candidate.sequence == sequence
            && candidate.row_id == row.row_id
            && candidate.message == row.message
            && candidate.serialized_length == row.serialized_length
        {
            Ok(true)
        } else {
            Err(StoreError::Read(crate::ReadErrorKind::InvalidCursor))
        };
    }
    let oversized = row.serialized_length > TASK_RESULT_MAX_BYTES as u64;
    if should_defer_row(
        budget.records,
        budget.bytes,
        row.serialized_length,
        oversized,
    ) {
        return Ok(false);
    }
    let validation = TaskMessageValidation::new(row.message);
    cursor.candidate = Some(TaskResultScanCandidate {
        sequence,
        row_id: row.row_id,
        message: row.message,
        serialized_length: row.serialized_length,
        validation_checkpoint: serde_json::to_string(&validation)?,
    });
    Ok(true)
}

fn current_validation(cursor: &TaskResultScanCursor) -> Result<TaskMessageValidation, StoreError> {
    let candidate = cursor
        .candidate
        .as_ref()
        .ok_or(StoreError::Read(crate::ReadErrorKind::InvalidCursor))?;
    serde_json::from_str(&candidate.validation_checkpoint)
        .map_err(|_| StoreError::Read(crate::ReadErrorKind::InvalidCursor))
}

fn update_validation(
    cursor: &mut TaskResultScanCursor,
    validation: &TaskMessageValidation,
) -> Result<(), StoreError> {
    let candidate = cursor
        .candidate
        .as_mut()
        .ok_or(StoreError::Read(crate::ReadErrorKind::InvalidCursor))?;
    candidate.validation_checkpoint = serde_json::to_string(validation)?;
    Ok(())
}

fn finish_scanned_row(
    transaction: &Transaction<'_>,
    run: &RunRecord,
    cursor: &mut TaskResultScanCursor,
    scanned: ScannedTaskResultRow,
    budget: &mut TaskResultScanBudget,
) -> Result<Option<TaskResultPage>, StoreError> {
    let ScannedTaskResultRow {
        row,
        oversized,
        metadata,
    } = scanned;
    budget.records += 1;
    budget.bytes = if oversized {
        TASK_RESULT_MAX_BYTES as u64
    } else {
        budget
            .bytes
            .checked_add(row.serialized_length)
            .ok_or(StoreError::Read(crate::ReadErrorKind::LimitExceeded))?
    };
    if is_task_result(&metadata) {
        let stream = metadata.first_text.ok_or(StoreError::Persistence(
            crate::PersistenceError::MalformedRecord,
        ))?;
        let source = TaskResultTextSource {
            scope: cursor.scope,
            row,
            text_length: metadata.text_length,
        };
        return task_result_text_page(transaction, run, &source, 0, stream).map(Some);
    }
    cursor.next_sequence = row.sequence.checked_sub(1);
    if oversized || cursor.next_sequence.is_none() {
        return Ok(Some(if cursor.next_sequence.is_some() {
            scanning_page(run, cursor)
        } else {
            TaskResultPage::NoResult { run: run.clone() }
        }));
    }
    Ok(None)
}

fn should_defer_row(records: usize, bytes: u64, serialized_length: u64, oversized: bool) -> bool {
    records > 0
        && (oversized
            || bytes
                .checked_add(serialized_length)
                .is_none_or(|total| total > TASK_RESULT_MAX_BYTES as u64))
}

fn is_task_result(metadata: &TaskMessageMetadata) -> bool {
    metadata.role == Role::Assistant && metadata.text_length > 0 && metadata.has_non_whitespace
}
