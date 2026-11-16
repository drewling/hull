use super::work_snapshot::load_cancellation;
use super::{
    ProjectId, Scope, SeatId, Store, StoreError, TaskId, parse_id, validate_project_exists,
};
use hull_core::{PendingWorkObligations, ProjectActiveWorkCandidate, ProjectActiveWorkPage};
use rusqlite::{OptionalExtension, TransactionBehavior, params};

/// One bounded tool page; work metadata remains in the same Store snapshot.
pub struct ProjectToolActiveWorkPage {
    pub work: ProjectActiveWorkPage,
    /// Sort key and title-truncation flag, in the same order as `work.items`.
    pub item_metadata: Vec<(bool, bool)>,
    pub next_after: Option<(bool, TaskId)>,
}

impl Store {
    /// Reads a bounded live page without changing the complete Project Home projection.
    ///
    /// Pages use separate snapshots; running-state changes can move items across the cursor.
    ///
    /// # Errors
    /// Returns an error for invalid bounds, missing projects, oversized cancellation data, or invalid records.
    pub fn project_tool_active_work_page(
        &self,
        project: ProjectId,
        after: Option<(bool, TaskId)>,
        limit: usize,
    ) -> Result<ProjectToolActiveWorkPage, StoreError> {
        self.project_tool_active_work_page_inner(project, after, limit, None)
    }

    /// Reads an active project's bounded work page for any live run owner.
    ///
    /// Run ownership, target activity, and work data share one SQLite snapshot.
    ///
    /// # Errors
    /// Returns an error for invalid run ownership, an archived/missing project, or invalid bounds.
    pub fn project_tool_active_work_page_for_run_owner(
        &self,
        run: hull_core::RunId,
        owner: SeatId,
        project: ProjectId,
        after: Option<(bool, TaskId)>,
        limit: usize,
    ) -> Result<ProjectToolActiveWorkPage, StoreError> {
        self.project_tool_active_work_page_inner(project, after, limit, Some((run, owner)))
    }

    fn project_tool_active_work_page_inner(
        &self,
        project: ProjectId,
        after: Option<(bool, TaskId)>,
        limit: usize,
        authority: Option<(hull_core::RunId, SeatId)>,
    ) -> Result<ProjectToolActiveWorkPage, StoreError> {
        if !(1..=100).contains(&limit) {
            return Err(StoreError::LimitExceeded);
        }
        self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
            if let Some((run, owner)) = authority {
                crate::runs::validate_live_run_owner(&transaction, run, owner)?;
                let active: bool = transaction.query_row(
                    "SELECT EXISTS(SELECT 1 FROM projects WHERE id=?1 AND archived_at IS NULL)",
                    [project.to_string()],
                    |row| row.get(0),
                )?;
                if !active {
                    return Err(StoreError::ProjectNotFound);
                }
            } else {
                validate_project_exists(&transaction, project)?;
            }
            let rows = {
                let mut statement = transaction.prepare(
                    "WITH candidates AS (
                        SELECT t.id, substr(t.title,1,256) AS title,
                            length(CAST(t.title AS BLOB))>length(CAST(substr(t.title,1,256) AS BLOB)) AS title_truncated,
                            EXISTS(SELECT 1 FROM runs r WHERE r.project_id=t.project_id AND r.task_id=t.id AND r.state='running') AS running,
                            (length(CAST(t.id AS BLOB)) > 64
                             OR COALESCE(length(CAST(t.owner AS BLOB)),0) > 64
                             OR COALESCE(length(CAST(t.mission_id AS BLOB)),0) > 64
                             OR COALESCE(length(CAST(t.slice_id AS BLOB)),0) > 64
                             OR (t.cancellation_revision IS NOT NULL AND (
                                 COALESCE(length(CAST(t.cancellation_reason AS BLOB)),0) > ?5
                                 OR COALESCE(length(CAST(t.cancellation_actor_json AS BLOB)),0) > 1024
                                 OR COALESCE(length(CAST(t.cancellation_declared_at AS BLOB)),0) > 128
                                 OR COALESCE(length(CAST(t.cancellation_source_task_id AS BLOB)),0) > 64
                                 OR COALESCE(length(CAST(t.cancellation_source_run_id AS BLOB)),0) > 64
                             ))) AS oversized
                        FROM tasks t WHERE t.project_id=?1
                          AND ((t.owner IS NOT NULL AND t.state='pending') OR EXISTS(SELECT 1 FROM runs r WHERE r.project_id=t.project_id AND r.task_id=t.id AND r.state='running'))
                    ) SELECT CASE WHEN length(CAST(id AS BLOB)) <= 64 THEN id END,title,title_truncated,running,oversized FROM candidates
                    WHERE ?2 IS NULL OR running<?2 OR (running=?2 AND id>?3)
                    ORDER BY running DESC,id ASC LIMIT ?4"
                )?;
                statement.query_map(params![project.to_string(), after.map(|value| value.0), after.map(|value| value.1.to_string()), i64::try_from(limit + 1).map_err(|source| StoreError::caused(StoreError::LimitExceeded, source))?, i64::try_from(super::MAX_WORK_OUTCOME_BYTES).map_err(|source| StoreError::caused(StoreError::LimitExceeded, source))?], |row| {
                    Ok((row.get::<_, Option<String>>(0)?, row.get::<_, String>(1)?, row.get::<_, bool>(2)?, row.get::<_, bool>(3)?, row.get::<_, bool>(4)?))
                })?.collect::<Result<Vec<_>, _>>()?
            };
            let has_more = rows.len() > limit;
            let mut items = Vec::new();
            let mut item_metadata = Vec::new();
            for (id, title, title_truncated, running, oversized) in rows.into_iter().take(limit) {
                if oversized { return Err(StoreError::LimitExceeded); }
                let task = parse_id::<TaskId>(&id.ok_or(StoreError::LimitExceeded)?)?;
                items.push(ProjectActiveWorkCandidate {
                    task, title,
                    scope: load_scope(&transaction, project, task)?,
                    cancellation: load_cancellation(&transaction, task)?,
                    pending_obligations: Ok(load_pending_obligations(&transaction, task)?),
                });
                item_metadata.push((running, title_truncated));
            }
            let next_after = if has_more { items.last().zip(item_metadata.last()).map(|(item, (running, _))| (*running, item.task)) } else { None };
            transaction.commit()?;
            Ok(ProjectToolActiveWorkPage { work: ProjectActiveWorkPage { project, items, has_more }, item_metadata, next_after })
        })
    }

    /// Reads all project tasks with a pending obligation or a persisted running run.
    ///
    /// Scope, cancellation, and pending-obligation facts are
    /// read in one SQLite transaction. A task without a persisted `WorkSnapshot` has unavailable
    /// scope rather than an inferred project-only scope. Complete reads set `has_more` to false.
    ///
    /// # Errors
    /// Returns an error if the project is missing, the database cannot be read, or persisted
    /// identifiers and scope data cannot be decoded.
    pub fn project_active_work(
        &self,
        project: ProjectId,
    ) -> Result<ProjectActiveWorkPage, StoreError> {
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
            validate_project_exists(&transaction, project)?;
            let task_rows = {
                let mut statement = transaction.prepare(
                    "SELECT t.id,t.title
                     FROM tasks t
                     WHERE t.project_id=?1
                       AND (
                         (t.owner IS NOT NULL AND t.state='pending')
                         OR EXISTS(SELECT 1 FROM runs r WHERE r.project_id=t.project_id AND r.task_id=t.id AND r.state='running')
                       )
                     ORDER BY
                       EXISTS(SELECT 1 FROM runs r WHERE r.project_id=t.project_id AND r.task_id=t.id AND r.state='running') DESC,
                       t.id ASC",
                )?;
                statement
                    .query_map([project.to_string()], |row| {
                        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
                    })?
                    .collect::<Result<Vec<_>, _>>()?
            };
            let mut items = Vec::with_capacity(task_rows.len());
            for (task_text, title) in task_rows {
                let task = parse_id::<TaskId>(&task_text)?;
                let scope = load_scope(&transaction, project, task)?;
                let cancellation = load_cancellation(&transaction, task)?;
                let pending_obligations = load_pending_obligations(&transaction, task)?;
                items.push(ProjectActiveWorkCandidate {
                    task,
                    title,
                    scope,
                    cancellation,
                    pending_obligations: Ok(pending_obligations),
                });
            }
            transaction.commit()?;
            Ok(ProjectActiveWorkPage {
                project,
                items,
                has_more: false,
            })
        })
    }
}

fn load_scope(
    transaction: &rusqlite::Transaction<'_>,
    project: ProjectId,
    task: TaskId,
) -> Result<Option<Scope>, StoreError> {
    let row: Option<(Option<String>, Option<String>)> = transaction
        .query_row(
            "SELECT mission_id,slice_id FROM tasks WHERE project_id=?1 AND id=?2 AND outcome IS NOT NULL",
            params![project.to_string(), task.to_string()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    let Some((mission_text, slice_text)) = row else {
        return Ok(None);
    };
    let mission = mission_text.map(|value| parse_id(&value)).transpose()?;
    let slice = slice_text.map(|value| parse_id(&value)).transpose()?;
    let scope = Scope::new(project, mission, slice)
        .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?;
    Ok(Some(scope))
}

fn load_pending_obligations(
    transaction: &rusqlite::Transaction<'_>,
    task: TaskId,
) -> Result<PendingWorkObligations, StoreError> {
    let count: i64 = transaction.query_row(
        "SELECT COUNT(*) FROM tasks WHERE id=?1 AND owner IS NOT NULL AND state='pending'",
        [task.to_string()],
        |row| row.get(0),
    )?;
    let mut statement = transaction.prepare(
        "SELECT owner FROM tasks WHERE id=?1 AND owner IS NOT NULL AND state='pending' ORDER BY owner",
    )?;
    let owner_rows = statement.query_map([task.to_string()], |row| row.get::<_, String>(0))?;
    let owner_seat_ids = owner_rows
        .map(|row| parse_id::<SeatId>(&row?))
        .collect::<Result<Vec<SeatId>, StoreError>>()?;
    Ok(PendingWorkObligations {
        count: usize::try_from(count)
            .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
        owner_seat_ids,
    })
}
