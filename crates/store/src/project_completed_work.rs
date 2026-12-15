use super::{ProjectId, Store, StoreError, parse_id, parse_timestamp, validate_project_exists};
use hull_core::{
    Actor, PROJECT_COMPLETED_WORK_PAGE_SIZE, PROJECT_COMPLETED_WORK_PREVIEW_CHARACTER_LIMIT,
    ProjectCompletedWorkItem, TaskId,
};
use rusqlite::{Transaction, TransactionBehavior, params};

type CompletedWorkRow = (
    i64,
    String,
    i64,
    i64,
    Option<String>,
    Option<i64>,
    Option<i64>,
    Option<String>,
    Option<String>,
    String,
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
        cleared: &hull_core::ClearedResults,
    ) -> Result<Vec<ProjectCompletedWorkItem>, StoreError> {
        if limit == 0 || limit > PROJECT_COMPLETED_WORK_PAGE_SIZE + 1 {
            return Err(StoreError::Read(crate::ReadErrorKind::LimitExceeded));
        }
        let limit = i64::try_from(limit)
            .map_err(|_| StoreError::Read(crate::ReadErrorKind::LimitExceeded))?;
        let offset = i64::try_from(offset)
            .map_err(|_| StoreError::Read(crate::ReadErrorKind::LimitExceeded))?;
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
            validate_project_exists(&transaction, project)?;
            let items = load_completed_work_page(&transaction, project, limit, offset, cleared)?;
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
    cleared: &hull_core::ClearedResults,
) -> Result<Vec<ProjectCompletedWorkItem>, StoreError> {
    let rows = {
        let mut statement = transaction.prepare(
            "SELECT rowid,id,revision,octet_length(title),accepted_at,outcome_revision,
                    CASE WHEN outcome_revision IS NOT NULL THEN octet_length(outcome_result) END,
                    outcome_source_task_id,outcome_actor_json,MAX(outcome_declared_at) OVER ()
             FROM tasks WHERE project_id=?1 AND state='completed' AND outcome_revision IS NOT NULL
               -- A reply task starts with the message that settled its original request.
               -- Only suppress an exact echo. Keep the request as the acceptance target.
               AND (accepted_at IS NOT NULL OR reply_message_id IS NULL
                    OR reply_message_id IS NOT json_extract(input_json,'$[0].id')
                    OR NOT EXISTS (
                        SELECT 1 FROM tasks AS request
                        WHERE request.project_id=?1 AND request.id<>tasks.id
                          AND request.reply_message_id=tasks.reply_message_id
                          AND request.state='completed' AND request.outcome_result=tasks.outcome_result
                    ))
               AND (?4 IS NULL OR outcome_declared_at > ?4)
               AND id NOT IN (SELECT value FROM json_each(?5))
             ORDER BY accepted_at IS NOT NULL,outcome_declared_at DESC,id DESC LIMIT ?2 OFFSET ?3",
        )?;
        statement
            .query_map(
                params![
                    project.to_string(),
                    limit,
                    offset,
                    cleared.through.map(|t| t.to_string()),
                    serde_json::json!(&cleared.tasks).to_string()
                ],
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
                        row.get(9)?,
                    ))
                },
            )?
            .collect::<Result<Vec<CompletedWorkRow>, _>>()?
    };
    rows.into_iter()
        .map(|row| parse_completed_work_row(transaction, row))
        .collect::<Result<Vec<_>, _>>()
}

fn parse_completed_work_row(
    transaction: &Transaction<'_>,
    row: CompletedWorkRow,
) -> Result<ProjectCompletedWorkItem, StoreError> {
    let (
        row_id,
        task,
        task_revision,
        title_bytes,
        accepted_at,
        outcome_revision,
        result_bytes,
        source_task,
        actor,
        latest_delivery,
    ) = row;
    let task = parse_id::<TaskId>(&task)?;
    let task_revision = u64::try_from(task_revision)
        .ok()
        .filter(|revision| *revision > 0)
        .ok_or(StoreError::Persistence(
            crate::PersistenceError::MalformedRecord,
        ))?;
    let limit = PROJECT_COMPLETED_WORK_PREVIEW_CHARACTER_LIMIT;
    let (title, title_truncated) = read_preview(transaction, row_id, "title", title_bytes, limit)?;
    let accepted_at = accepted_at
        .map(|value| parse_timestamp(&value))
        .transpose()?;
    let (outcome_revision, result_preview, result_preview_has_more) = match outcome_revision {
        Some(revision) => {
            let revision = u64::try_from(revision)
                .ok()
                .filter(|revision| *revision > 0)
                .ok_or(StoreError::Persistence(
                    crate::PersistenceError::MalformedRecord,
                ))?;
            let source_task = parse_id::<TaskId>(source_task.as_deref().ok_or(
                StoreError::Persistence(crate::PersistenceError::MalformedRecord),
            )?)?;
            if source_task != task {
                return Err(StoreError::Persistence(
                    crate::PersistenceError::MalformedRecord,
                ));
            }
            let (preview, has_more) = read_preview(
                transaction,
                row_id,
                "outcome_result",
                result_bytes.ok_or(StoreError::Persistence(
                    crate::PersistenceError::MalformedRecord,
                ))?,
                limit,
            )?;
            (Some(revision), Some(preview), has_more)
        }
        None if source_task.is_none() && result_bytes.is_none() && actor.is_none() => {
            (None, None, false)
        }
        None => {
            return Err(StoreError::Persistence(
                crate::PersistenceError::MalformedRecord,
            ));
        }
    };
    let delivered_by = match actor
        .map(|actor| serde_json::from_str::<Actor>(&actor))
        .transpose()?
    {
        Some(Actor::Seat(seat)) => Some(seat),
        Some(Actor::User | Actor::System) | None => None,
    };
    Ok(ProjectCompletedWorkItem {
        latest_delivery: parse_timestamp(&latest_delivery)?,
        task,
        task_revision,
        title,
        title_truncated,
        accepted_at,
        outcome_revision,
        result_preview,
        result_preview_has_more,
        delivered_by,
    })
}

pub(crate) fn read_preview(
    transaction: &Transaction<'_>,
    row_id: i64,
    column: &str,
    total_bytes: i64,
    character_limit: usize,
) -> Result<(String, bool), StoreError> {
    let total_bytes = u64::try_from(total_bytes)
        .map_err(|_| StoreError::Persistence(crate::PersistenceError::MalformedRecord))?;
    // Every UTF-8 character fits in four bytes, even at the preview boundary.
    let length = usize::try_from(total_bytes.min((character_limit * 4) as u64))
        .map_err(|_| StoreError::Read(crate::ReadErrorKind::LimitExceeded))?;
    let blob = transaction.blob_open(rusqlite::MAIN_DB, "tasks", column, row_id, true)?;
    let mut bytes = vec![0; length];
    blob.read_at_exact(&mut bytes, 0)?;
    let (text, _) = crate::work_outcome::decode_text_page(&bytes, 0, total_bytes)?;
    let preview: String = text
        .split('\0')
        .next()
        .unwrap_or_default()
        .chars()
        .take(character_limit)
        .collect();
    let truncated = u64::try_from(preview.len())
        .map_err(|_| StoreError::Read(crate::ReadErrorKind::LimitExceeded))?
        < total_bytes;
    Ok((preview, truncated))
}
