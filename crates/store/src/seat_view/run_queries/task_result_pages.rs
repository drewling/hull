use crate::{RunRecord, StoreError, cursor_signing::CursorKeyFile, parse_id};
use hull_core::{MessageId, ProjectId, Role, RunId, RunState, SeatId, TaskId};
use rusqlite::{OptionalExtension, Transaction, params};

mod cursor;
mod json;
pub use cursor::TaskResultCursor;
pub(super) use cursor::TaskResultScanCursor;
pub(super) use json::TaskTextStreamCursor;
use json::{TaskMessageMetadata, task_message_metadata, task_text_chunk};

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
        cursor.sign(key_file.ok_or(StoreError::CursorSigningUnavailable)?)?;
    }
    Ok(page)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct TaskResultScope {
    pub(crate) caller_run: RunId,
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

pub(super) fn task_transcript_row(
    transaction: &Transaction<'_>,
    run: RunId,
    sequence: u64,
) -> Result<Option<TaskTranscriptRow>, StoreError> {
    let sequence = i64::try_from(sequence).map_err(|_| StoreError::InvalidTranscriptCursor)?;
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
        return Err(StoreError::MalformedRecord);
    }
    crate::parse_timestamp(&created_at)?;
    Ok(Some(TaskTranscriptRow {
        row_id,
        sequence: u64::try_from(sequence).map_err(|_| StoreError::MalformedRecord)?,
        message: parse_id(&message)?,
        serialized_length: u64::try_from(length).map_err(|_| StoreError::MalformedRecord)?,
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
        .map(|sequence| u64::try_from(sequence).map_err(|_| StoreError::MalformedRecord))
        .transpose()
}

#[derive(Clone, Copy)]
pub(super) struct TaskResultIdentity {
    pub(super) caller_run: RunId,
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
        || scope.caller_owner != identity.caller_owner
        || scope.project != identity.project
        || scope.task != identity.task
        || scope.target_run != record.context.run
        || record.context.task() != Some(identity.task)
        || record.state != RunState::Completed
        || scope.high_water_sequence != current_high_water
    {
        return Err(StoreError::InvalidTranscriptCursor);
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
    let (text, next_stream) = task_text_chunk(
        transaction,
        source.row.row_id,
        source.row.serialized_length,
        stream,
        TASK_RESULT_TEXT_PAGE_BYTES,
    )?;
    if text.is_empty() {
        return Err(StoreError::InvalidTranscriptCursor);
    }
    let next_offset = offset
        .checked_add(u64::try_from(text.len()).map_err(|_| StoreError::LimitExceeded)?)
        .ok_or(StoreError::LimitExceeded)?;
    let next_cursor = if next_offset < source.text_length {
        Some(TaskResultCursor::text(
            source.scope,
            &source.row,
            source.text_length,
            next_offset,
            next_stream.ok_or(StoreError::MalformedRecord)?,
        ))
    } else if next_offset == source.text_length {
        None
    } else {
        return Err(StoreError::MalformedRecord);
    };
    Ok(TaskResultPage::Text {
        run: run.clone(),
        message: source.row.message,
        text,
        next_cursor,
    })
}

fn scanning_page(run: &RunRecord, cursor: &TaskResultScanCursor) -> TaskResultPage {
    TaskResultPage::Scanning {
        run: run.clone(),
        cursor: TaskResultCursor::scan(cursor),
    }
}

pub(super) fn task_result_scan_page(
    transaction: &Transaction<'_>,
    run: &RunRecord,
    cursor: &mut TaskResultScanCursor,
) -> Result<TaskResultPage, StoreError> {
    let mut records = 0_usize;
    let mut bytes = 0_u64;
    while let Some(sequence) = cursor.next_sequence {
        if records >= TASK_RESULT_MAX_RECORDS || bytes >= TASK_RESULT_MAX_BYTES as u64 {
            return Ok(scanning_page(run, cursor));
        }
        let Some(row) = task_transcript_row(transaction, cursor.scope.target_run, sequence)? else {
            return if sequence == 0 {
                Ok(TaskResultPage::NoResult { run: run.clone() })
            } else {
                Err(StoreError::TranscriptGap)
            };
        };
        let oversized = row.serialized_length > TASK_RESULT_MAX_BYTES as u64;
        if should_defer_row(records, bytes, row.serialized_length, oversized) {
            return Ok(scanning_page(run, cursor));
        }
        let metadata =
            task_message_metadata(transaction, row.row_id, row.message, row.serialized_length)?;
        records += 1;
        bytes = if oversized {
            TASK_RESULT_MAX_BYTES as u64
        } else {
            bytes
                .checked_add(row.serialized_length)
                .ok_or(StoreError::LimitExceeded)?
        };
        if is_task_result(&metadata) {
            let stream = metadata.first_text.ok_or(StoreError::MalformedRecord)?;
            let source = TaskResultTextSource {
                scope: cursor.scope,
                row,
                text_length: metadata.text_length,
            };
            return task_result_text_page(transaction, run, &source, 0, stream);
        }
        cursor.next_sequence = row.sequence.checked_sub(1);
        if oversized || cursor.next_sequence.is_none() {
            return if cursor.next_sequence.is_some() {
                Ok(scanning_page(run, cursor))
            } else {
                Ok(TaskResultPage::NoResult { run: run.clone() })
            };
        }
    }
    Ok(TaskResultPage::NoResult { run: run.clone() })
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
