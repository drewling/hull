use super::{ProjectId, Store, StoreError, parse_id, parse_timestamp, validate_project_exists};
use hull_core::{PROJECT_COMPLETED_WORK_PREVIEW_CHARACTER_LIMIT, ProjectCompletedWorkItem, TaskId};
use rusqlite::{Transaction, TransactionBehavior, params};

/// Number of completed results displayed per Project Home page.
pub const PROJECT_COMPLETED_WORK_PAGE_SIZE: usize = 5;

type CompletedWorkRow = (
    String,
    i64,
    String,
    i64,
    Option<String>,
    Option<i64>,
    Option<String>,
    i64,
    Option<String>,
);

impl Store {
    /// Reads bounded result previews first, then accepted completed tasks for Project Home.
    ///
    /// Full canonical outcome text and evidence are available through the paged outcome read.
    ///
    /// # Errors
    /// Returns an error if the project is missing or persisted work metadata is malformed.
    pub fn project_completed_work(
        &self,
        project: ProjectId,
        limit: usize,
        offset: usize,
    ) -> Result<Vec<ProjectCompletedWorkItem>, StoreError> {
        if limit == 0 || limit > PROJECT_COMPLETED_WORK_PAGE_SIZE + 1 {
            return Err(StoreError::LimitExceeded);
        }
        let limit = i64::try_from(limit).map_err(|_| StoreError::LimitExceeded)?;
        let offset = i64::try_from(offset).map_err(|_| StoreError::LimitExceeded)?;
        let preview_limit = i64::try_from(PROJECT_COMPLETED_WORK_PREVIEW_CHARACTER_LIMIT)
            .map_err(|source| StoreError::caused(StoreError::LimitExceeded, source))?;
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
            validate_project_exists(&transaction, project)?;
            let items =
                load_completed_work_page(&transaction, project, limit, offset, preview_limit)?;
            transaction.commit()?;
            Ok(items)
        })
    }
}

fn load_completed_work_page(
    transaction: &Transaction<'_>,
    project: ProjectId,
    limit: i64,
    offset: i64,
    preview_limit: i64,
) -> Result<Vec<ProjectCompletedWorkItem>, StoreError> {
    let rows = {
        let mut statement = transaction.prepare(
            "SELECT id,revision,substr(title,1,?4),
                    CASE WHEN length(CAST(title AS BLOB))>length(CAST(substr(title,1,?4) AS BLOB)) THEN 1 ELSE 0 END,
                    accepted_at,outcome_revision,
                    CASE WHEN outcome_revision IS NOT NULL THEN substr(outcome_result,1,?4) END,
                    CASE WHEN outcome_revision IS NOT NULL AND length(CAST(outcome_result AS BLOB))>length(CAST(substr(outcome_result,1,?4) AS BLOB)) THEN 1 ELSE 0 END,
                    outcome_source_task_id
             FROM tasks WHERE project_id=?1 AND state='completed'
             ORDER BY accepted_at IS NOT NULL,outcome_declared_at DESC,id DESC LIMIT ?2 OFFSET ?3",
        )?;
        statement
            .query_map(
                params![project.to_string(), limit, offset, preview_limit],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                        row.get(5)?,
                        row.get(6)?,
                        row.get(7)?,
                        row.get(8)?,
                    ))
                },
            )?
            .collect::<Result<Vec<CompletedWorkRow>, _>>()?
    };
    rows.into_iter()
        .map(parse_completed_work_row)
        .collect::<Result<Vec<_>, _>>()
}

fn parse_completed_work_row(row: CompletedWorkRow) -> Result<ProjectCompletedWorkItem, StoreError> {
    let (
        task,
        task_revision,
        title,
        title_truncated,
        accepted_at,
        outcome_revision,
        result_preview,
        has_more,
        source_task,
    ) = row;
    let task = parse_id::<TaskId>(&task)?;
    let task_revision = u64::try_from(task_revision)
        .ok()
        .filter(|revision| *revision > 0)
        .ok_or(StoreError::MalformedRecord)?;
    let title_truncated = parse_boolean(title_truncated)?;
    let accepted_at = accepted_at
        .map(|value| parse_timestamp(&value))
        .transpose()?;
    let (outcome_revision, result_preview, result_preview_has_more) = match outcome_revision {
        Some(revision) => {
            let revision = u64::try_from(revision)
                .ok()
                .filter(|revision| *revision > 0)
                .ok_or(StoreError::MalformedRecord)?;
            let source_task = source_task
                .as_deref()
                .map(parse_id::<TaskId>)
                .transpose()?
                .ok_or(StoreError::MalformedRecord)?;
            if source_task != task {
                return Err(StoreError::MalformedRecord);
            }
            let preview = result_preview.ok_or(StoreError::MalformedRecord)?;
            (Some(revision), Some(preview), parse_boolean(has_more)?)
        }
        None if source_task.is_none() && result_preview.is_none() && has_more == 0 => {
            (None, None, false)
        }
        None => return Err(StoreError::MalformedRecord),
    };
    Ok(ProjectCompletedWorkItem {
        task,
        task_revision,
        title,
        title_truncated,
        accepted_at,
        outcome_revision,
        result_preview,
        result_preview_has_more,
    })
}

fn parse_boolean(value: i64) -> Result<bool, StoreError> {
    match value {
        0 => Ok(false),
        1 => Ok(true),
        _ => Err(StoreError::MalformedRecord),
    }
}
