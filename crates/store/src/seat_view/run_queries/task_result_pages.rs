use crate::{RunRecord, StoreError, cursor_signing::CursorKeyFile, parse_id};
use hull_core::{MessageId, ProjectId, Role, RunId, RunState, SeatId, TaskId};
use rusqlite::{OptionalExtension, Transaction, params};

mod cursor;
pub(super) use cursor::TaskResultScanCursor;
pub use cursor::{TaskResultCursor, TaskResultScanCandidate};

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

#[derive(Clone, Copy, Debug)]
pub(super) struct TaskMessageMetadata {
    pub(super) role: Role,
    pub(super) text_length: u64,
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

fn parse_task_role(role: &str) -> Result<Role, StoreError> {
    match role {
        "system" => Ok(Role::System),
        "hook_note" => Ok(Role::HookNote),
        "user" => Ok(Role::User),
        "assistant" => Ok(Role::Assistant),
        "tool" => Ok(Role::Tool),
        _ => Err(StoreError::MalformedRecord),
    }
}

pub(super) fn task_message_metadata(
    transaction: &Transaction<'_>,
    row: &TaskTranscriptRow,
) -> Result<TaskMessageMetadata, StoreError> {
    let valid: bool = transaction.query_row(
        "SELECT json_valid(message_json) FROM transcripts WHERE id=?1",
        [row.row_id],
        |record| record.get(0),
    )?;
    if !valid {
        return Err(StoreError::MalformedRecord);
    }
    let fields = transaction.query_row(
        "SELECT json_type(message_json),json_type(message_json,'$.id'),
                CAST(message_json ->> '$.id' AS TEXT),
                json_type(message_json,'$.role'),
                CAST(message_json ->> '$.role' AS TEXT),
                json_type(message_json,'$.content'),
                (SELECT count(*) FROM json_each(message_json) WHERE key='id'),
                (SELECT count(*) FROM json_each(message_json) WHERE key='role'),
                (SELECT count(*) FROM json_each(message_json) WHERE key='content'),
                (SELECT count(*) FROM json_each(message_json) WHERE key='sender_label'),
                (SELECT count(*) FROM json_each(message_json) WHERE key='display_text'),
                (SELECT count(*) FROM json_each(message_json) WHERE key='covered_up_to')
         FROM transcripts WHERE id=?1",
        [row.row_id],
        |record| {
            Ok((
                record.get::<_, Option<String>>(0)?,
                record.get::<_, Option<String>>(1)?,
                record.get::<_, String>(2)?,
                record.get::<_, Option<String>>(3)?,
                record.get::<_, String>(4)?,
                record.get::<_, Option<String>>(5)?,
                record.get::<_, i64>(6)?,
                record.get::<_, i64>(7)?,
                record.get::<_, i64>(8)?,
                record.get::<_, i64>(9)?,
                record.get::<_, i64>(10)?,
                record.get::<_, i64>(11)?,
            ))
        },
    )?;
    let (
        root_type,
        id_type,
        id,
        role_type,
        role,
        content_type,
        id_count,
        role_count,
        content_count,
        sender_count,
        display_count,
        covered_count,
    ) = fields;
    if root_type.as_deref() != Some("object")
        || id_type.as_deref() != Some("text")
        || role_type.as_deref() != Some("text")
        || content_type.as_deref() != Some("array")
        || id_count != 1
        || role_count != 1
        || content_count != 1
        || sender_count > 1
        || display_count > 1
        || covered_count > 1
        || parse_id::<MessageId>(&id)? != row.message
    {
        return Err(StoreError::MalformedRecord);
    }
    let role = parse_task_role(&role)?;
    let text_length = task_text_length(transaction, row.row_id)?;
    Ok(TaskMessageMetadata { role, text_length })
}

fn task_text_length(transaction: &Transaction<'_>, row_id: i64) -> Result<u64, StoreError> {
    let mut statement = transaction.prepare(
        "SELECT CAST(block.key AS INTEGER),json_type(block.value),
                json_type(block.value,'$.type'),CAST(block.value ->> '$.type' AS TEXT),
                json_type(block.value,'$.value'),
                (SELECT count(*) FROM json_each(block.value) WHERE key='type'),
                (SELECT count(*) FROM json_each(block.value) WHERE key='value'),
                CASE WHEN block.value ->> '$.type'='text'
                     THEN json_type(block.value,'$.value.text') END,
                CASE WHEN block.value ->> '$.type'='text'
                     THEN (SELECT count(*) FROM json_each(block.value,'$.value') WHERE key='text') END,
                CASE WHEN block.value ->> '$.type'='text'
                     THEN length(CAST(block.value ->> '$.value.text' AS BLOB)) END
         FROM transcripts AS transcript,
              json_each(transcript.message_json,'$.content') AS block
         WHERE transcript.id=?1 ORDER BY CAST(block.key AS INTEGER)",
    )?;
    let mut rows = statement.query([row_id])?;
    let mut expected_index = 0_i64;
    let mut total = 0_u64;
    while let Some(block) = rows.next()? {
        let index: i64 = block.get(0)?;
        let object_type: Option<String> = block.get(1)?;
        let kind_type: Option<String> = block.get(2)?;
        let kind: String = block.get(3)?;
        let value_type: Option<String> = block.get(4)?;
        let kind_count: i64 = block.get(5)?;
        let value_count: i64 = block.get(6)?;
        if index != expected_index
            || object_type.as_deref() != Some("object")
            || kind_type.as_deref() != Some("text")
            || value_type.as_deref() != Some("object")
            || kind_count != 1
            || value_count != 1
        {
            return Err(StoreError::MalformedRecord);
        }
        if kind == "text" {
            let text_type: Option<String> = block.get(7)?;
            let text_count: Option<i64> = block.get(8)?;
            let length: Option<i64> = block.get(9)?;
            if text_type.as_deref() != Some("text") || text_count != Some(1) {
                return Err(StoreError::MalformedRecord);
            }
            let length = u64::try_from(length.ok_or(StoreError::MalformedRecord)?)
                .map_err(|_| StoreError::MalformedRecord)?;
            total = total.checked_add(length).ok_or(StoreError::LimitExceeded)?;
        } else if !matches!(kind.as_str(), "image" | "tool_call" | "tool_result") {
            return Err(StoreError::MalformedRecord);
        }
        expected_index = expected_index
            .checked_add(1)
            .ok_or(StoreError::LimitExceeded)?;
    }
    Ok(total)
}

pub(super) fn task_text_chunk(
    transaction: &Transaction<'_>,
    row_id: i64,
    offset: u64,
    text_length: u64,
    max_bytes: usize,
) -> Result<String, StoreError> {
    if offset > text_length || max_bytes == 0 {
        return Err(StoreError::InvalidTranscriptCursor);
    }
    if offset == text_length {
        return Ok(String::new());
    }
    let offset = i64::try_from(offset).map_err(|_| StoreError::InvalidTranscriptCursor)?;
    let limit = i64::try_from(max_bytes.checked_add(3).ok_or(StoreError::LimitExceeded)?)
        .map_err(|_| StoreError::LimitExceeded)?;
    let end = offset.checked_add(limit).ok_or(StoreError::LimitExceeded)?;
    let mut statement = transaction.prepare(
        "WITH text_blocks AS (
             SELECT CAST(block.key AS INTEGER) AS block_index,
                    block.value ->> '$.value.text' AS text,
                    length(CAST(block.value ->> '$.value.text' AS BLOB)) AS byte_length
             FROM transcripts AS transcript,
                  json_each(transcript.message_json,'$.content') AS block
             WHERE transcript.id=?1 AND block.value ->> '$.type'='text'
         ), spans AS (
             SELECT block_index,text,byte_length,
                    COALESCE(SUM(byte_length) OVER (
                        ORDER BY block_index ROWS BETWEEN UNBOUNDED PRECEDING AND 1 PRECEDING
                    ),0) AS start
             FROM text_blocks
         )
         SELECT substr(CAST(text AS BLOB),max(1,?2-start+1),
                       min(start+byte_length,?3)-max(start,?2))
         FROM spans WHERE start<?3 AND start+byte_length>?2 ORDER BY block_index",
    )?;
    let mut rows = statement.query(params![row_id, offset, end])?;
    let mut bytes = Vec::with_capacity(max_bytes.saturating_add(3));
    while let Some(row) = rows.next()? {
        let part: Vec<u8> = row.get(0)?;
        if bytes.len().saturating_add(part.len()) > max_bytes.saturating_add(3) {
            return Err(StoreError::MalformedRecord);
        }
        bytes.extend_from_slice(&part);
    }
    if bytes.is_empty()
        || bytes
            .first()
            .is_some_and(|byte| byte & 0b1100_0000 == 0b1000_0000)
    {
        return Err(StoreError::InvalidTranscriptCursor);
    }
    let limit = max_bytes.min(bytes.len());
    let valid_length = match std::str::from_utf8(&bytes[..limit]) {
        Ok(_) => limit,
        Err(error) if error.error_len().is_none() => error.valid_up_to(),
        Err(error) if error.valid_up_to() == 0 => {
            return Err(StoreError::InvalidTranscriptCursor);
        }
        Err(_) => return Err(StoreError::MalformedRecord),
    };
    if valid_length == 0 {
        return Err(StoreError::InvalidTranscriptCursor);
    }
    bytes.truncate(valid_length);
    String::from_utf8(bytes).map_err(|_| StoreError::MalformedRecord)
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
    source: TaskResultTextSource,
    offset: u64,
) -> Result<TaskResultPage, StoreError> {
    let text = task_text_chunk(
        transaction,
        source.row.row_id,
        offset,
        source.text_length,
        TASK_RESULT_TEXT_PAGE_BYTES,
    )?;
    if text.is_empty() {
        return Err(StoreError::InvalidTranscriptCursor);
    }
    let next_offset = offset
        .checked_add(u64::try_from(text.len()).map_err(|_| StoreError::LimitExceeded)?)
        .ok_or(StoreError::LimitExceeded)?;
    let next_cursor = (next_offset < source.text_length).then(|| {
        TaskResultCursor::text(source.scope, &source.row, source.text_length, next_offset)
    });
    Ok(TaskResultPage::Text {
        run: run.clone(),
        message: source.row.message,
        text,
        next_cursor,
    })
}

fn scanning_page(run: &RunRecord, cursor: TaskResultScanCursor) -> TaskResultPage {
    TaskResultPage::Scanning {
        run: run.clone(),
        cursor: TaskResultCursor::scan(cursor),
    }
}

pub(super) fn task_result_scan_page(
    transaction: &Transaction<'_>,
    run: &RunRecord,
    mut cursor: TaskResultScanCursor,
) -> Result<TaskResultPage, StoreError> {
    if let Some(candidate) = cursor.candidate.take() {
        let row = task_transcript_row(transaction, cursor.scope.target_run, candidate.sequence)?
            .ok_or(StoreError::InvalidTranscriptCursor)?;
        let metadata = task_message_metadata(transaction, &row)?;
        if row.row_id != candidate.row_id
            || row.message != candidate.message
            || row.serialized_length != candidate.serialized_length
            || metadata.role != Role::Assistant
            || metadata.text_length != candidate.text_length
            || candidate.text_scan_offset >= candidate.text_length
            || cursor.next_sequence != Some(candidate.sequence)
        {
            return Err(StoreError::InvalidTranscriptCursor);
        }
        let chunk = task_text_chunk(
            transaction,
            row.row_id,
            candidate.text_scan_offset,
            metadata.text_length,
            TASK_RESULT_MAX_BYTES,
        )?;
        if !chunk.trim().is_empty() {
            let source = TaskResultTextSource {
                scope: cursor.scope,
                row,
                text_length: metadata.text_length,
            };
            return task_result_text_page(transaction, run, source, 0);
        }
        let next_offset = candidate
            .text_scan_offset
            .checked_add(u64::try_from(chunk.len()).map_err(|_| StoreError::LimitExceeded)?)
            .ok_or(StoreError::LimitExceeded)?;
        if next_offset < metadata.text_length {
            cursor.candidate = Some(TaskResultScanCandidate {
                text_scan_offset: next_offset,
                ..candidate
            });
            return Ok(scanning_page(run, cursor));
        }
        cursor.next_sequence = candidate.sequence.checked_sub(1);
        return if cursor.next_sequence.is_some() {
            Ok(scanning_page(run, cursor))
        } else {
            Ok(TaskResultPage::NoResult { run: run.clone() })
        };
    }

    let mut records = 0_usize;
    let mut bytes = 0_u64;
    loop {
        let Some(sequence) = cursor.next_sequence else {
            return Ok(TaskResultPage::NoResult { run: run.clone() });
        };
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
        if records > 0
            && (oversized
                || bytes
                    .checked_add(row.serialized_length)
                    .is_none_or(|total| total > TASK_RESULT_MAX_BYTES as u64))
        {
            return Ok(scanning_page(run, cursor));
        }
        let metadata = task_message_metadata(transaction, &row)?;
        records += 1;
        bytes = if oversized {
            TASK_RESULT_MAX_BYTES as u64
        } else {
            bytes
                .checked_add(row.serialized_length)
                .ok_or(StoreError::LimitExceeded)?
        };
        if metadata.role == Role::Assistant && metadata.text_length > 0 {
            let chunk = task_text_chunk(
                transaction,
                row.row_id,
                0,
                metadata.text_length,
                TASK_RESULT_MAX_BYTES,
            )?;
            if !chunk.trim().is_empty() {
                let source = TaskResultTextSource {
                    scope: cursor.scope,
                    row,
                    text_length: metadata.text_length,
                };
                return task_result_text_page(transaction, run, source, 0);
            }
            let text_scan_offset =
                u64::try_from(chunk.len()).map_err(|_| StoreError::LimitExceeded)?;
            if text_scan_offset < metadata.text_length {
                cursor.candidate = Some(TaskResultScanCandidate {
                    row_id: row.row_id,
                    sequence: row.sequence,
                    message: row.message,
                    serialized_length: row.serialized_length,
                    text_length: metadata.text_length,
                    text_scan_offset,
                });
                return Ok(scanning_page(run, cursor));
            }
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
}
