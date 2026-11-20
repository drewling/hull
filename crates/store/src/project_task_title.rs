use crate::{ProjectId, Store, StoreError, TaskId, validate_project_exists};
use hull_core::{ProjectTaskTitleCursor, ProjectTaskTitlePage, WORK_OUTCOME_TEXT_PAGE_BYTES};
use rusqlite::{OptionalExtension, TransactionBehavior, params};

type ProjectTitleRow = (
    String,
    Option<i64>,
    Option<i64>,
    Option<Vec<u8>>,
    Option<Vec<u8>>,
);

impl Store {
    /// Reads one bounded page of a project task's title for an authorized user.
    ///
    /// The task revision is rechecked for every continuation; callers must restart after a stale
    /// cursor rather than combine title fragments from different task snapshots.
    pub fn get_project_task_title_page_for_user(
        &self,
        authorized_projects: &[ProjectId],
        project: ProjectId,
        task: TaskId,
        cursor: Option<ProjectTaskTitleCursor>,
    ) -> Result<ProjectTaskTitlePage, StoreError> {
        if !authorized_projects.contains(&project) {
            return Err(StoreError::WorkNotAuthorized);
        }
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
            validate_project_exists(&transaction, project)?;
            let page = load_title_page(&transaction, project, task, cursor)?;
            transaction.commit()?;
            Ok(page)
        })
    }
}

fn load_title_page(
    transaction: &rusqlite::Transaction<'_>,
    project: ProjectId,
    task: TaskId,
    cursor: Option<ProjectTaskTitleCursor>,
) -> Result<ProjectTaskTitlePage, StoreError> {
    if cursor
        .as_ref()
        .is_some_and(|cursor| cursor.project != project || cursor.task != task)
    {
        return Err(StoreError::InvalidContinuationCursor);
    }
    let offset = cursor.as_ref().map_or(0, |cursor| cursor.byte_offset);
    let row = load_title_row(transaction, task, offset)?;
    build_title_page(project, task, cursor, offset, row)
}

fn load_title_row(
    transaction: &rusqlite::Transaction<'_>,
    task: TaskId,
    offset: u64,
) -> Result<ProjectTitleRow, StoreError> {
    let start = i64::try_from(offset)
        .ok()
        .and_then(|value| value.checked_add(1))
        .ok_or(StoreError::InvalidContinuationCursor)?;
    let limit = i64::try_from(WORK_OUTCOME_TEXT_PAGE_BYTES)
        .map_err(|source| StoreError::caused(StoreError::LimitExceeded, source))?;
    transaction
        .query_row(
            "SELECT project_id,revision,length(CAST(title AS BLOB)),
                    substr(CAST(title AS BLOB),?2,?3),substr(CAST(title AS BLOB),?2,1)
             FROM tasks WHERE id=?1",
            params![task.to_string(), start, limit],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                ))
            },
        )
        .optional()?
        .ok_or(StoreError::TaskNotFound)
}

fn build_title_page(
    project: ProjectId,
    task: TaskId,
    cursor: Option<ProjectTaskTitleCursor>,
    offset: u64,
    row: ProjectTitleRow,
) -> Result<ProjectTaskTitlePage, StoreError> {
    let (stored_project, revision, total_bytes, bytes, first_byte) = row;
    if crate::parse_id::<ProjectId>(&stored_project)? != project {
        return Err(StoreError::ProjectNotFound);
    }
    let task_revision = revision
        .and_then(|value| u64::try_from(value).ok())
        .filter(|revision| *revision > 0)
        .ok_or(StoreError::MalformedRecord)?;
    let total_title_bytes = total_bytes
        .and_then(|value| u64::try_from(value).ok())
        .ok_or(StoreError::MalformedRecord)?;
    validate_title_cursor(cursor.as_ref(), task_revision, offset, total_title_bytes)?;
    let bytes = bytes.ok_or(StoreError::MalformedRecord)?;
    let (title, consumed) = decode_title_chunk(bytes, offset, total_title_bytes, first_byte)?;
    let next_offset = offset
        .checked_add(consumed)
        .ok_or(StoreError::InvalidContinuationCursor)?;
    let has_more = next_offset < total_title_bytes;
    let next_cursor = has_more.then_some(ProjectTaskTitleCursor {
        project,
        task,
        task_revision,
        byte_offset: next_offset,
    });
    Ok(ProjectTaskTitlePage {
        project,
        task,
        task_revision,
        byte_offset: offset,
        title,
        total_title_bytes,
        has_more,
        next_cursor,
    })
}

fn validate_title_cursor(
    cursor: Option<&ProjectTaskTitleCursor>,
    revision: u64,
    offset: u64,
    total_bytes: u64,
) -> Result<(), StoreError> {
    if let Some(cursor) = cursor {
        if cursor.task_revision != revision {
            return Err(StoreError::RevisionConflict);
        }
        if cursor.byte_offset >= total_bytes {
            return Err(StoreError::InvalidContinuationCursor);
        }
    }
    if offset > total_bytes {
        return Err(StoreError::InvalidContinuationCursor);
    }
    Ok(())
}

fn decode_title_chunk(
    bytes: Vec<u8>,
    offset: u64,
    total_bytes: u64,
    first_byte: Option<Vec<u8>>,
) -> Result<(String, u64), StoreError> {
    if offset < total_bytes {
        if bytes.is_empty() {
            return Err(StoreError::MalformedRecord);
        }
        let first_byte = first_byte
            .and_then(|bytes| bytes.first().copied())
            .ok_or(StoreError::MalformedRecord)?;
        if first_byte & 0b1100_0000 == 0b1000_0000 {
            return Err(StoreError::InvalidContinuationCursor);
        }
    }
    let bytes_length = u64::try_from(bytes.len())
        .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?;
    let page_end = offset
        .checked_add(bytes_length)
        .ok_or(StoreError::MalformedRecord)?;
    if page_end > total_bytes {
        return Err(StoreError::MalformedRecord);
    }
    match std::str::from_utf8(&bytes) {
        Ok(title) => Ok((title.to_owned(), bytes_length)),
        Err(error) if error.error_len().is_none() => {
            if page_end >= total_bytes {
                return Err(StoreError::MalformedRecord);
            }
            let valid = bytes
                .get(..error.valid_up_to())
                .ok_or(StoreError::MalformedRecord)?;
            let title = std::str::from_utf8(valid)
                .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?;
            let consumed = u64::try_from(valid.len())
                .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?;
            if consumed == 0 {
                return Err(StoreError::MalformedRecord);
            }
            Ok((title.to_owned(), consumed))
        }
        Err(error) => Err(StoreError::caused(StoreError::MalformedRecord, error)),
    }
}
