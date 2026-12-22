use super::{AttemptId, ProjectId, RunId, SeatId, Store, StoreError, TaskId, parse_id};
use rusqlite::params;

#[cfg(test)]
mod tests;

impl Store {
    /// Lists the dedicated checkouts of live seats in the selected project.
    ///
    /// # Errors
    /// Returns an error for a stale caller, unavailable project or unreadable checkout.
    pub fn project_seat_checkouts(
        &self,
        project: ProjectId,
        caller: (RunId, AttemptId, SeatId),
    ) -> Result<Vec<(String, std::path::PathBuf)>, StoreError> {
        use std::os::unix::ffi::OsStringExt;
        self.with_connection(|connection| {
            let transaction = connection.unchecked_transaction()?;
            validate_project_target(&transaction, project, caller)?;
            let mut statement = transaction.prepare(
                "SELECT name, checkout_path FROM seats WHERE project_id=?1 AND checkout_path IS NOT NULL",
            )?;
            statement.query_map([project.to_string()], |row| {
                Ok((row.get(0)?, std::ffi::OsString::from_vec(row.get(1)?).into()))
            })?.collect::<Result<Vec<_>, _>>().map_err(StoreError::from)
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
            return Err(StoreError::Read(crate::ReadErrorKind::LimitExceeded));
        }
        self.with_connection(|connection| {
            let transaction = connection.unchecked_transaction()?;
            validate_project_target(&transaction, project, caller)?;
            let mut statement = transaction.prepare(
                "SELECT t.rowid,t.id,octet_length(t.title),t.owner,t.state, t.requester_seat IS ?4,
                   EXISTS(SELECT 1 FROM runs r WHERE r.project_id=t.project_id AND r.task_id=t.id AND r.state='running') AS recorded_running
                 FROM tasks t WHERE t.project_id=?1 AND t.id>COALESCE(?2,'')
                   AND (EXISTS(SELECT 1 FROM pending_messages p WHERE p.task_id=t.id AND p.claimed_run IS NULL)
                        OR (t.owner IS NOT NULL AND t.state='pending'
                            AND NOT EXISTS(SELECT 1 FROM runs r WHERE r.task_id=t.id))
                        OR recorded_running)
                 ORDER BY t.id LIMIT ?3",
            )?;
            let rows = statement.query_map(params![project.to_string(), after.map(|id| id.to_string()),
                i64::try_from(limit + 1).map_err(|source| StoreError::caused(StoreError::Read(crate::ReadErrorKind::LimitExceeded), source))?, caller.2.to_string()], |row| {
                Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?, row.get::<_, i64>(2)?,
                    row.get::<_, Option<String>>(3)?, row.get::<_, String>(4)?, row.get::<_, bool>(5)?, row.get::<_, bool>(6)?))
            })?;
            let mut items = Vec::new();
            for row in rows {
                let (row_id, id, title_bytes, owner, state, sent, recorded_running) = row?;
                let owner = owner.map(|value| parse_id(&value)).transpose()?;
                let (prefix, _) = crate::project_completed_work::read_preview(&transaction, row_id, "title", title_bytes, 257)?;
                let mut characters = prefix.chars();
                let title = characters.by_ref().take(256).collect();
                let title_truncated = characters.next().is_some();
                items.push(hull_core::ProjectActiveWorkListItem {
                    task: parse_id(&id)?, title, title_truncated,
                    owner, assigned_by_you_to: owner.filter(|_| sent),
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
            return Err(StoreError::Read(crate::ReadErrorKind::LimitExceeded));
        }
        self.with_connection(|connection| {
            let transaction = connection.unchecked_transaction()?;
            let (count, pending): (i64, i64) = transaction.query_row(
                "SELECT COUNT(*),COUNT(*) FILTER (WHERE state='pending') FROM tasks WHERE project_id=?1",
                [project.to_string()],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )?;
            let total_count = u64::try_from(count)
                .map_err(|source| StoreError::caused(StoreError::Persistence(crate::PersistenceError::MalformedRecord), source))?;
            let pending_count = u64::try_from(pending)
                .map_err(|source| StoreError::caused(StoreError::Persistence(crate::PersistenceError::MalformedRecord), source))?;
            let mut statement = transaction.prepare(
                "SELECT id,title,owner,state FROM tasks WHERE project_id=?1 AND id>COALESCE(?2,'') ORDER BY id LIMIT ?3",
            )?;
            let rows = statement.query_map(params![project.to_string(), after.map(|id| id.to_string()), i64::try_from(limit + 1).map_err(|source| StoreError::caused(StoreError::Read(crate::ReadErrorKind::LimitExceeded), source))?], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?, row.get::<_, Option<String>>(2)?, row.get::<_, String>(3)?))
            })?;
            let mut items = Vec::new();
            for row in rows {
                let (id, title, owner, state) = row?;
                items.push(hull_core::ProjectWorkItem {
                    task: parse_id(&id)?,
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

fn validate_project_target(
    transaction: &rusqlite::Transaction<'_>,
    project: ProjectId,
    caller: (RunId, AttemptId, SeatId),
) -> Result<(), StoreError> {
    let (run, attempt, owner) = caller;
    let source = crate::runs::load_run(transaction, run)?;
    crate::runs::validate_live_run(transaction, &source, owner)?;
    if source.attempt != attempt {
        return Err(StoreError::Work(crate::WorkErrorKind::WrongOwner));
    }
    crate::seat_view::validate_seat_scope(transaction, source.context.project(), owner)?;
    let visible: bool = transaction.query_row(
        "SELECT EXISTS(SELECT 1 FROM projects WHERE id=?1 AND archived_at IS NULL)",
        [project.to_string()],
        |row| row.get(0),
    )?;
    if !visible {
        return Err(StoreError::Project(crate::ProjectErrorKind::NotFound));
    }
    Ok(())
}
