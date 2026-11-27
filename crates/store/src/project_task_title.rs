use crate::{ProjectId, Store, StoreError, TaskId, validate_project_exists};
use hull_core::{ProjectTaskTitleCursor, ProjectTaskTitlePage, WORK_OUTCOME_TEXT_PAGE_BYTES};
use rusqlite::{OptionalExtension, TransactionBehavior, params};

type ProjectTitleRow = (String, Option<i64>, Option<i64>, i64);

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
            return Err(StoreError::Work(crate::WorkErrorKind::NotAuthorized));
        }
        self.with_connection(move |connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
            validate_project_exists(&transaction, project)?;
            let page = load_title_page(&transaction, project, task, cursor.as_ref())?;
            transaction.commit()?;
            Ok(page)
        })
    }
}

fn load_title_page(
    transaction: &rusqlite::Transaction<'_>,
    project: ProjectId,
    task: TaskId,
    cursor: Option<&ProjectTaskTitleCursor>,
) -> Result<ProjectTaskTitlePage, StoreError> {
    if cursor.is_some_and(|cursor| cursor.project != project || cursor.task != task) {
        return Err(StoreError::Read(crate::ReadErrorKind::InvalidCursor));
    }
    let offset = cursor.map_or(0, |cursor| cursor.byte_offset);
    i64::try_from(offset)
        .ok()
        .and_then(|value| value.checked_add(1))
        .ok_or(StoreError::Read(crate::ReadErrorKind::InvalidCursor))?;
    let row = load_title_row(transaction, task)?;
    build_title_page(transaction, project, task, cursor, row)
}

fn load_title_row(
    transaction: &rusqlite::Transaction<'_>,
    task: TaskId,
) -> Result<ProjectTitleRow, StoreError> {
    transaction
        .query_row(
            "SELECT project_id,revision,octet_length(title),rowid FROM tasks WHERE id=?1",
            params![task.to_string()],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .optional()?
        .ok_or(StoreError::Work(crate::WorkErrorKind::TaskNotFound))
}

fn build_title_page(
    transaction: &rusqlite::Transaction<'_>,
    project: ProjectId,
    task: TaskId,
    cursor: Option<&ProjectTaskTitleCursor>,
    row: ProjectTitleRow,
) -> Result<ProjectTaskTitlePage, StoreError> {
    let offset = cursor.map_or(0, |cursor| cursor.byte_offset);
    let (stored_project, revision, total_bytes, row_id) = row;
    if crate::parse_id::<ProjectId>(&stored_project)? != project {
        return Err(StoreError::Project(crate::ProjectErrorKind::NotFound));
    }
    let task_revision = revision
        .and_then(|value| u64::try_from(value).ok())
        .filter(|revision| *revision > 0)
        .ok_or(StoreError::Persistence(
            crate::PersistenceError::MalformedRecord,
        ))?;
    let total_title_bytes = total_bytes
        .and_then(|value| u64::try_from(value).ok())
        .ok_or(StoreError::Persistence(
            crate::PersistenceError::MalformedRecord,
        ))?;
    validate_title_cursor(cursor, task_revision, offset, total_title_bytes)?;
    let start = usize::try_from(offset)
        .map_err(|_| StoreError::Read(crate::ReadErrorKind::InvalidCursor))?;
    let remaining = total_title_bytes
        .checked_sub(offset)
        .ok_or(StoreError::Read(crate::ReadErrorKind::InvalidCursor))?;
    let length =
        usize::try_from(remaining.min(WORK_OUTCOME_TEXT_PAGE_BYTES as u64)).map_err(|source| {
            StoreError::caused(
                StoreError::Read(crate::ReadErrorKind::LimitExceeded),
                source,
            )
        })?;
    let blob = transaction.blob_open(rusqlite::MAIN_DB, "tasks", "title", row_id, true)?;
    let mut bytes = vec![0; length];
    blob.read_at_exact(&mut bytes, start)?;
    if offset < total_title_bytes && bytes.is_empty() {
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
    let (title, consumed) =
        crate::work_outcome::decode_text_page(&bytes, offset, total_title_bytes)?;
    let next_offset = offset
        .checked_add(consumed)
        .ok_or(StoreError::Read(crate::ReadErrorKind::InvalidCursor))?;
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
            return Err(StoreError::Command(
                crate::CommandErrorKind::RevisionConflict,
            ));
        }
        if cursor.byte_offset >= total_bytes {
            return Err(StoreError::Read(crate::ReadErrorKind::InvalidCursor));
        }
    }
    if offset > total_bytes {
        return Err(StoreError::Read(crate::ReadErrorKind::InvalidCursor));
    }
    Ok(())
}
