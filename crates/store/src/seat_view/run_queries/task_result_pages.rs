use crate::{RunRecord, StoreError, cursor_signing::CursorKeyFile};
use hull_core::{AttemptId, Message, MessageId, ProjectId, Role, RunId, RunState, SeatId, TaskId};
use rusqlite::{OptionalExtension, Transaction, params};

mod cursor;
pub use cursor::TaskResultCursor;

const TASK_RESULT_MAX_RECORDS: usize = 100;
const TASK_RESULT_MAX_BYTES: u64 = 1_048_576;
/// Largest stored message a task result page will load; larger results fail with `LimitExceeded`.
const TASK_RESULT_MESSAGE_LIMIT_BYTES: u64 = 64 * 1024 * 1024;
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

/// Scans completed-run transcript rows from `next_sequence` downward for the newest non-blank
/// assistant message, deferring to a `Scanning` page after 100 rows or 1 MiB.
pub(super) fn task_result_scan_page(
    transaction: &Transaction<'_>,
    run: &RunRecord,
    scope: TaskResultScope,
    mut sequence: u64,
) -> Result<TaskResultPage, StoreError> {
    let (mut records, mut bytes) = (0_usize, 0_u64);
    loop {
        if records > 0 && (records >= TASK_RESULT_MAX_RECORDS || bytes >= TASK_RESULT_MAX_BYTES) {
            return Ok(TaskResultPage::Scanning {
                run: run.clone(),
                cursor: TaskResultCursor::scan(scope, sequence),
            });
        }
        let Some(row) = task_message_row(transaction, scope.target_run, sequence)? else {
            return if sequence == 0 {
                Ok(TaskResultPage::NoResult { run: run.clone() })
            } else {
                Err(StoreError::Read(crate::ReadErrorKind::TranscriptGap))
            };
        };
        records += 1;
        bytes = bytes.saturating_add(row.length);
        if let Some(text) = result_text(&row.message) {
            return task_result_text_page(run, scope, sequence, row, &text, 0);
        }
        let Some(previous) = sequence.checked_sub(1) else {
            return Ok(TaskResultPage::NoResult { run: run.clone() });
        };
        sequence = previous;
    }
}

/// Re-reads the row a text cursor names and returns the next page of its text.
pub(super) fn continue_task_result_text(
    transaction: &Transaction<'_>,
    run: &RunRecord,
    scope: TaskResultScope,
    cursor: &TaskResultCursor,
) -> Result<TaskResultPage, StoreError> {
    let TaskResultCursor::Text {
        sequence,
        message,
        serialized_length,
        text_length,
        text_offset,
        ..
    } = cursor
    else {
        return Err(StoreError::Read(crate::ReadErrorKind::InvalidCursor));
    };
    let invalid = || StoreError::Read(crate::ReadErrorKind::InvalidCursor);
    let row = task_message_row(transaction, scope.target_run, *sequence)?.ok_or_else(invalid)?;
    let text = result_text(&row.message).ok_or_else(invalid)?;
    if *sequence > scope.high_water_sequence
        || row.message.id() != *message
        || row.length != *serialized_length
        || text.len() as u64 != *text_length
    {
        return Err(invalid());
    }
    task_result_text_page(run, scope, *sequence, row, &text, *text_offset)
}

struct MessageRow {
    message: Message,
    length: u64,
}

fn task_message_row(
    transaction: &Transaction<'_>,
    run: RunId,
    sequence: u64,
) -> Result<Option<MessageRow>, StoreError> {
    let sequence = i64::try_from(sequence)
        .map_err(|_| StoreError::Read(crate::ReadErrorKind::InvalidCursor))?;
    let limit = i64::try_from(TASK_RESULT_MESSAGE_LIMIT_BYTES)
        .map_err(|_| StoreError::Read(crate::ReadErrorKind::LimitExceeded))?;
    let raw: Option<(i64, Option<String>)> = transaction
        .query_row(
            "SELECT octet_length(message_json),
                    IIF(octet_length(message_json)<=?3,message_json,NULL)
             FROM transcripts WHERE run_id=?1 AND sequence=?2",
            params![run.to_string(), sequence, limit],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    let Some((length, json)) = raw else {
        return Ok(None);
    };
    let json = json.ok_or(StoreError::Read(crate::ReadErrorKind::LimitExceeded))?;
    let message: Message = serde_json::from_str(&json)?;
    Ok(Some(MessageRow {
        message,
        length: u64::try_from(length)
            .map_err(|_| StoreError::Persistence(crate::PersistenceError::MalformedRecord))?,
    }))
}

/// The text of a non-blank assistant message: its text blocks concatenated.
fn result_text(message: &Message) -> Option<String> {
    if message.role() != Role::Assistant {
        return None;
    }
    let text: String = message
        .content()
        .iter()
        .filter_map(|block| match block {
            hull_core::ContentBlock::Text { text } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    (!text.trim().is_empty()).then_some(text)
}

fn task_result_text_page(
    run: &RunRecord,
    scope: TaskResultScope,
    sequence: u64,
    row: MessageRow,
    text: &str,
    offset: u64,
) -> Result<TaskResultPage, StoreError> {
    let invalid = || StoreError::Read(crate::ReadErrorKind::InvalidCursor);
    let start = usize::try_from(offset).map_err(|_| invalid())?;
    if start >= text.len() || !text.is_char_boundary(start) {
        return Err(invalid());
    }
    let mut end = text.len().min(start + TASK_RESULT_TEXT_PAGE_BYTES);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    let message = row.message.id();
    let next_cursor = (end < text.len()).then(|| {
        TaskResultCursor::text(
            scope,
            sequence,
            message,
            row.length,
            text.len() as u64,
            end as u64,
        )
    });
    Ok(TaskResultPage::Text {
        run: run.clone(),
        message,
        text: text[start..end].to_owned(),
        next_cursor,
    })
}
