use super::{AttemptId, ProjectId, RunId, SeatId, Store, StoreError, TaskId, parse_id};
use rusqlite::{OptionalExtension, TransactionBehavior, params};

/// A relative work move authorized by the current run and the displayed order revision.
#[derive(Clone, Copy)]
pub struct ReorderWorkInput {
    pub project: ProjectId,
    pub task: TaskId,
    pub before: Option<TaskId>,
    pub expected_revision: u64,
    pub caller: (RunId, AttemptId, SeatId),
}

#[cfg(test)]
mod tests;

impl Store {
    /// Moves one task before another task, or to the end, without changing its work state.
    ///
    /// # Errors
    /// Rejects stale order revisions, invalid targets, unavailable projects and stale callers.
    pub fn reorder_work(&self, input: ReorderWorkInput) -> Result<(), StoreError> {
        self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            validate_project_target(&transaction, input.project, input.caller)?;
            let project = input.project.to_string();
            let task = input.task.to_string();
            let (current, revision): (i64, i64) = transaction.query_row(
                "SELECT work_order,work_order_revision FROM tasks WHERE project_id=?1 AND id=?2",
                params![project, task], |row| Ok((row.get(0)?, row.get(1)?)),
            ).optional()?.ok_or(StoreError::TaskNotFound)?;
            if u64::try_from(revision).ok() != Some(input.expected_revision) {
                return Err(StoreError::RevisionConflict);
            }
            if input.before == Some(input.task) {
                transaction.commit()?;
                return Ok(());
            }
            let destination = if let Some(before) = input.before {
                let order: i64 = transaction.query_row(
                    "SELECT work_order FROM tasks WHERE project_id=?1 AND id=?2",
                    params![project, before.to_string()], |row| row.get(0),
                ).optional()?.ok_or(StoreError::TaskNotFound)?;
                if order > current { order - 1 } else { order }
            } else {
                transaction.query_row("SELECT MAX(work_order) FROM tasks WHERE project_id=?1", [&project], |row| row.get(0))?
            };
            if destination < current {
                transaction.execute(
                    "UPDATE tasks SET work_order=work_order+1,work_order_revision=work_order_revision+1 WHERE project_id=?1 AND work_order>=?2 AND work_order<?3 AND id<>?4",
                    params![project, destination, current, task],
                )?;
            } else if destination > current {
                transaction.execute(
                    "UPDATE tasks SET work_order=work_order-1,work_order_revision=work_order_revision+1 WHERE project_id=?1 AND work_order>?2 AND work_order<=?3 AND id<>?4",
                    params![project, current, destination, task],
                )?;
            }
            if destination != current {
                transaction.execute("UPDATE tasks SET work_order=?3,work_order_revision=work_order_revision+1 WHERE project_id=?1 AND id=?2", params![project, task, destination])?;
            }
            transaction.commit()?;
            Ok(())
        })
    }

    /// Validates the live caller and explicitly selected active project in one snapshot.
    ///
    /// # Errors
    /// Returns an error if the caller is stale or unauthorized, or the project is unavailable.
    pub fn validate_project_target_for_run_owner(
        &self,
        project: ProjectId,
        caller: (RunId, AttemptId, SeatId),
    ) -> Result<(), StoreError> {
        self.with_connection(|connection| {
            let transaction = connection.unchecked_transaction()?;
            validate_project_target(&transaction, project, caller)?;
            transaction.commit()?;
            Ok(())
        })
    }

    /// Reads one live keyset page of active work for an unarchived project.
    ///
    /// Caller authority, project visibility and task rows share one snapshot. Pages are separate
    /// reads; concurrent changes can affect later pages. Titles are limited to 256 characters.
    ///
    /// # Errors
    /// Returns an error for an invalid live caller, unavailable project, invalid limit, or malformed data.
    pub fn active_project_work_page(
        &self,
        project: ProjectId,
        after: Option<TaskId>,
        limit: usize,
        caller: (RunId, AttemptId, SeatId),
    ) -> Result<hull_core::ProjectActiveWorkListPage, StoreError> {
        if limit == 0 || limit > 100 {
            return Err(StoreError::LimitExceeded);
        }
        self.with_connection(|connection| {
            let transaction = connection.unchecked_transaction()?;
            validate_project_target(&transaction, project, caller)?;
            validate_work_cursor(&transaction, project, after)?;
            let mut statement = transaction.prepare(
                "SELECT t.id,substr(t.title,1,256),length(t.title)>256,t.owner,t.state,
                   EXISTS(SELECT 1 FROM runs r WHERE r.project_id=t.project_id AND r.task_id=t.id AND r.state='running') AS recorded_running,
                   t.work_order,t.work_order_revision
                 FROM tasks t WHERE t.project_id=?1
                   AND (?2 IS NULL OR (t.work_order,t.id)>((SELECT work_order FROM tasks WHERE project_id=?1 AND id=?2),?2))
                   AND ((t.owner IS NOT NULL AND t.state='pending') OR recorded_running)
                 ORDER BY t.work_order,t.id LIMIT ?3",
            )?;
            let rows = statement.query_map(params![project.to_string(), after.map(|id| id.to_string()),
                i64::try_from(limit + 1).map_err(|source| StoreError::caused(StoreError::LimitExceeded, source))?], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?, row.get::<_, bool>(2)?,
                    row.get::<_, Option<String>>(3)?, row.get::<_, String>(4)?, row.get::<_, bool>(5)?,
                    row.get::<_, i64>(6)?, row.get::<_, i64>(7)?))
            })?;
            let mut items = Vec::new();
            for row in rows {
                let (id, title, title_truncated, owner, state, recorded_running, work_order, work_order_revision) = row?;
                items.push(hull_core::ProjectActiveWorkListItem {
                    task: parse_id(&id)?, work_order: u64::try_from(work_order).map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?, work_order_revision: u64::try_from(work_order_revision).map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?, title, title_truncated,
                    owner: owner.map(|value| parse_id(&value)).transpose()?,
                    state: super::parse_task_state(&state)?, recorded_running,
                });
            }
            drop(statement);
            let has_more = items.len() > limit;
            items.truncate(limit);
            let next_after = if has_more { items.last().map(|item| item.task) } else { None };
            transaction.commit()?;
            Ok(hull_core::ProjectActiveWorkListPage { project, items, next_after })
        })
    }

    /// Reads a bounded live keyset page of authoritative project tasks and a total count.
    ///
    /// Pages reflect separate transactions; concurrent changes can change later pages.
    ///
    /// # Errors
    ///
    /// Returns an error for a zero or oversized limit, database failure, or malformed task data.
    pub fn project_work_page(
        &self,
        project: ProjectId,
        after: Option<TaskId>,
        limit: usize,
    ) -> Result<hull_core::ProjectWorkPage, StoreError> {
        if limit == 0 || limit > 500 {
            return Err(StoreError::LimitExceeded);
        }
        self.with_connection(|connection| {
            let transaction = connection.unchecked_transaction()?;
            let (count, pending): (i64, i64) = transaction.query_row(
                "SELECT COUNT(*),COUNT(*) FILTER (WHERE state='pending') FROM tasks WHERE project_id=?1",
                [project.to_string()],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )?;
            let total_count = u64::try_from(count)
                .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?;
            let pending_count = u64::try_from(pending)
                .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?;
            validate_work_cursor(&transaction, project, after)?;
            let mut statement = transaction.prepare(
                "SELECT id,title,owner,state,work_order,work_order_revision FROM tasks WHERE project_id=?1
                 AND (?2 IS NULL OR (work_order,id)>((SELECT work_order FROM tasks WHERE project_id=?1 AND id=?2),?2))
                 ORDER BY work_order,id LIMIT ?3",
            )?;
            let rows = statement.query_map(params![project.to_string(), after.map(|id| id.to_string()), i64::try_from(limit + 1).map_err(|source| StoreError::caused(StoreError::LimitExceeded, source))?], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?, row.get::<_, Option<String>>(2)?, row.get::<_, String>(3)?, row.get::<_, i64>(4)?, row.get::<_, i64>(5)?))
            })?;
            let mut items = Vec::new();
            for row in rows {
                let (id, title, owner, state, work_order, work_order_revision) = row?;
                items.push(hull_core::ProjectWorkItem {
                    task: parse_id(&id)?, work_order: u64::try_from(work_order).map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?, work_order_revision: u64::try_from(work_order_revision).map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
                    title,
                    owner: owner.map(|value| parse_id(&value)).transpose()?,
                    state: super::parse_task_state(&state)?,
                });
            }
            drop(statement);
            let has_more = items.len() > limit;
            items.truncate(limit);
            let next_after = if has_more { items.last().map(|item| item.task) } else { None };
            transaction.commit()?;
            Ok(hull_core::ProjectWorkPage { items, next_after, total_count, pending_count })
        })
    }
}

pub(super) fn validate_work_cursor(
    transaction: &rusqlite::Transaction<'_>,
    project: ProjectId,
    after: Option<TaskId>,
) -> Result<(), StoreError> {
    if let Some(after) = after {
        let exists: bool = transaction.query_row(
            "SELECT EXISTS(SELECT 1 FROM tasks WHERE project_id=?1 AND id=?2)",
            params![project.to_string(), after.to_string()],
            |row| row.get(0),
        )?;
        if !exists {
            return Err(StoreError::TaskNotFound);
        }
    }
    Ok(())
}

fn validate_project_target(
    transaction: &rusqlite::Transaction<'_>,
    project: ProjectId,
    caller: (RunId, AttemptId, SeatId),
) -> Result<(), StoreError> {
    let (run, attempt, owner) = caller;
    let source = crate::runs::load_run(transaction, run)?;
    crate::runs::validate_live_run(transaction, &source, owner)?;
    if source.attempt != attempt {
        return Err(StoreError::WrongOwner);
    }
    crate::seat_view::validate_seat_scope(transaction, source.context.project(), owner)?;
    let visible: bool = transaction.query_row(
        "SELECT EXISTS(SELECT 1 FROM projects WHERE id=?1 AND archived_at IS NULL)",
        [project.to_string()],
        |row| row.get(0),
    )?;
    if !visible {
        return Err(StoreError::ProjectNotFound);
    }
    Ok(())
}
