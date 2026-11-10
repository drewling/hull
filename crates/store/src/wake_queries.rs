use super::{
    ProjectId, Store, StoreError, Timestamp, WakeId, WakeIntent, WakeState, parse_id,
    parse_timestamp, parse_wake_failure, parse_wake_state, parse_wake_stop_reason,
};
use rusqlite::params;

/// Maximum number of due wake intents returned by one bounded query.
pub const MAX_DUE_WAKE_PAGE_SIZE: usize = 500;

/// One stable-key page of due wake intents.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DueWakePage {
    pub wakes: Vec<WakeIntent>,
    /// Resume after this wake to read the next page, or `None` when the scan is complete.
    pub next_cursor: Option<WakeId>,
}

impl Store {
    /// Reads one page of due wake intents ordered by durable wake ID.
    ///
    /// Use `next_cursor` until it is `None`, then restart the next poll from the beginning. The
    /// cursor is stable when earlier wakes are delivered or deferred during the scan.
    ///
    /// # Errors
    /// Returns [`StoreError::LimitExceeded`] for an invalid page size, or
    /// [`StoreError::WakeCursorInvalid`] if the cursor does not belong to this project.
    pub fn pending_wakes_due_page(
        &self,
        project: ProjectId,
        now: Timestamp,
        after: Option<WakeId>,
        limit: usize,
    ) -> Result<DueWakePage, StoreError> {
        if limit == 0 || limit > MAX_DUE_WAKE_PAGE_SIZE {
            return Err(StoreError::LimitExceeded);
        }
        self.with_connection(|connection| {
            if let Some(cursor) = after {
                let exists: bool = connection.query_row(
                    "SELECT EXISTS(SELECT 1 FROM wake_intents WHERE id=?1 AND project_id=?2)",
                    params![cursor.to_string(), project.to_string()],
                    |row| row.get(0),
                )?;
                if !exists {
                    return Err(StoreError::WakeCursorInvalid);
                }
            }

            let mut statement = connection.prepare(
                "SELECT id,project_id,task_id,target_seat,state,attempts,revision,next_attempt_at,last_failure,stop_reason,continuation_context
                 FROM wake_intents WHERE project_id=?1 AND state='pending' AND stop_reason IS NULL
                 AND (next_attempt_at IS NULL OR next_attempt_at<=?2)
                 AND (?3 IS NULL OR id>?3) ORDER BY id LIMIT ?4",
            )?;
            let rows = statement.query_map(
                params![
                    project.to_string(),
                    now.as_utc().to_rfc3339(),
                    after.map(|cursor| cursor.to_string()),
                    i64::try_from(limit + 1)
                        .map_err(|source| StoreError::caused(StoreError::LimitExceeded, source))?,
                ],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, String>(3)?,
                        row.get::<_, String>(4)?,
                        row.get::<_, i64>(5)?,
                        row.get::<_, i64>(6)?,
                        row.get::<_, Option<String>>(7)?,
                        row.get::<_, Option<String>>(8)?,
                        row.get::<_, Option<String>>(9)?,
                        row.get::<_, Option<String>>(10)?,
                    ))
                },
            )?;
            let mut wakes = Vec::new();
            for row in rows {
                let (id, project, task, target, state, attempts, revision, next_attempt_at, last_failure, stop_reason, continuation_context) = row?;
                wakes.push(WakeIntent {
                    id: parse_id(&id)?,
                    project: parse_id(&project)?,
                    task: parse_id(&task)?,
                    target: parse_id(&target)?,
                    state: parse_wake_state(&state)?,
                    attempts: u32::try_from(attempts)
                        .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
                    revision: u64::try_from(revision)
                        .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
                    next_attempt_at: next_attempt_at.map(|value| parse_timestamp(&value)).transpose()?,
                    last_failure: last_failure.map(|value| parse_wake_failure(&value)).transpose()?,
                    stop_reason: stop_reason.map(|value| parse_wake_stop_reason(&value)).transpose()?,
                    continuation_context,
                });
            }
            let next_cursor = (wakes.len() > limit).then(|| wakes[limit - 1].id);
            wakes.truncate(limit);
            Ok(DueWakePage { wakes, next_cursor })
        })
    }

    /// Lists undelivered wake intents for a project in insertion order.
    ///
    /// # Errors
    ///
    /// Returns an error if the database is unavailable or a persisted wake is malformed.
    pub fn pending_wakes(&self, project: ProjectId) -> Result<Vec<WakeIntent>, StoreError> {
        self.with_connection(|connection| {
            let mut statement = connection.prepare("SELECT id,project_id,task_id,target_seat,state,attempts,revision,next_attempt_at,last_failure,stop_reason,continuation_context FROM wake_intents WHERE project_id=?1 AND state='pending' AND stop_reason IS NULL ORDER BY rowid")?;
            let rows = statement.query_map([project.to_string()], |row| Ok((row.get::<_,String>(0)?,row.get::<_,String>(1)?,row.get::<_,String>(2)?,row.get::<_,String>(3)?,row.get::<_,String>(4)?,row.get::<_,i64>(5)?,row.get::<_,i64>(6)?,row.get::<_,Option<String>>(7)?,row.get::<_,Option<String>>(8)?,row.get::<_,Option<String>>(9)?,row.get::<_,Option<String>>(10)?)))?;
            let mut wakes = Vec::new();
            for row in rows {
                let (id, project, task, target, state, attempts, revision, next_attempt_at, last_failure, stop_reason, continuation_context) = row?;
                wakes.push(WakeIntent {
                    id: parse_id(&id)?,
                    project: parse_id(&project)?,
                    task: parse_id(&task)?,
                    target: parse_id(&target)?,
                    state: parse_wake_state(&state)?,
                    attempts: u32::try_from(attempts).map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
                    revision: u64::try_from(revision).map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
                    next_attempt_at: next_attempt_at.map(|value| parse_timestamp(&value)).transpose()?,
                    last_failure: last_failure.map(|value| parse_wake_failure(&value)).transpose()?,
                    stop_reason: stop_reason.map(|value| parse_wake_stop_reason(&value)).transpose()?,
                    continuation_context,
                });
            }
            Ok(wakes)
        })
    }

    /// Returns pending, delivered, and stopped wake history for a project, bounded by `limit`.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::LimitExceeded`] for an invalid limit, or a database/record error.
    pub fn wake_history(
        &self,
        project: ProjectId,
        limit: usize,
    ) -> Result<Vec<WakeIntent>, StoreError> {
        if limit == 0 || limit > 10_000 {
            return Err(StoreError::LimitExceeded);
        }
        self.with_connection(|connection| {
            let mut statement = connection.prepare(
                "SELECT id,project_id,task_id,target_seat,state,attempts,revision,next_attempt_at,last_failure,stop_reason,continuation_context
                 FROM wake_intents WHERE project_id=?1 ORDER BY rowid LIMIT ?2",
            )?;
            let rows = statement.query_map(
                params![project.to_string(), i64::try_from(limit + 1).map_err(|source| StoreError::caused(StoreError::LimitExceeded, source))?],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, String>(3)?,
                        row.get::<_, String>(4)?,
                        row.get::<_, i64>(5)?,
                        row.get::<_, i64>(6)?,
                        row.get::<_, Option<String>>(7)?,
                        row.get::<_, Option<String>>(8)?,
                        row.get::<_, Option<String>>(9)?,
                        row.get::<_, Option<String>>(10)?,
                    ))
                },
            )?;
            let mut wakes = Vec::new();
            for row in rows {
                if wakes.len() == limit {
                    return Err(StoreError::LimitExceeded);
                }
                let (id, project, task, target, state, attempts, revision, next_attempt_at, last_failure, stop_reason, continuation_context) = row?;
                let stop_reason = stop_reason
                    .map(|value| parse_wake_stop_reason(&value))
                    .transpose()?;
                wakes.push(WakeIntent {
                    id: parse_id(&id)?,
                    project: parse_id(&project)?,
                    task: parse_id(&task)?,
                    target: parse_id(&target)?,
                    state: if stop_reason.is_some() { WakeState::Stopped } else { parse_wake_state(&state)? },
                    attempts: u32::try_from(attempts).map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
                    revision: u64::try_from(revision).map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
                    next_attempt_at: next_attempt_at.map(|value| parse_timestamp(&value)).transpose()?,
                    last_failure: last_failure.map(|value| parse_wake_failure(&value)).transpose()?,
                    stop_reason,
                    continuation_context,
                });
            }
            Ok(wakes)
        })
    }

    /// Returns pending wakes whose persisted retry time is due, in insertion order.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::LimitExceeded`] for an invalid limit, or a database/record error.
    pub fn pending_wakes_due(
        &self,
        project: ProjectId,
        now: Timestamp,
        limit: usize,
    ) -> Result<Vec<WakeIntent>, StoreError> {
        if limit == 0 || limit > 10_000 {
            return Err(StoreError::LimitExceeded);
        }
        self.with_connection(|connection| {
            let mut statement = connection.prepare(
                "SELECT id,project_id,task_id,target_seat,state,attempts,revision,next_attempt_at,last_failure,stop_reason,continuation_context
                 FROM wake_intents WHERE project_id=?1 AND state='pending' AND stop_reason IS NULL
                 AND (next_attempt_at IS NULL OR next_attempt_at<=?2) ORDER BY rowid LIMIT ?3",
            )?;
            let rows = statement.query_map(
                params![
                    project.to_string(),
                    now.as_utc().to_rfc3339(),
                    i64::try_from(limit + 1).map_err(|source| StoreError::caused(StoreError::LimitExceeded, source))?,
                ],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, String>(3)?,
                        row.get::<_, String>(4)?,
                        row.get::<_, i64>(5)?,
                        row.get::<_, i64>(6)?,
                        row.get::<_, Option<String>>(7)?,
                        row.get::<_, Option<String>>(8)?,
                        row.get::<_, Option<String>>(9)?,
                        row.get::<_, Option<String>>(10)?,
                    ))
                },
            )?;
            let mut wakes = Vec::new();
            for row in rows {
                let (id, project, task, target, state, attempts, revision, next_attempt_at, last_failure, stop_reason, continuation_context) = row?;
                if wakes.len() == limit {
                    return Err(StoreError::LimitExceeded);
                }
                wakes.push(WakeIntent {
                    id: parse_id(&id)?,
                    project: parse_id(&project)?,
                    task: parse_id(&task)?,
                    target: parse_id(&target)?,
                    state: parse_wake_state(&state)?,
                    attempts: u32::try_from(attempts).map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
                    revision: u64::try_from(revision).map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
                    next_attempt_at: next_attempt_at.map(|value| parse_timestamp(&value)).transpose()?,
                    last_failure: last_failure.map(|value| parse_wake_failure(&value)).transpose()?,
                    stop_reason: stop_reason.map(|value| parse_wake_stop_reason(&value)).transpose()?,
                    continuation_context,
                });
            }
            Ok(wakes)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hull_core::{CommandId, TaskId};

    #[test]
    fn due_wake_pages_reach_later_rows_without_repeating_ids() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(directory.path().join("store.sqlite")).unwrap();
        let project = ProjectId::new();
        store
            .create_project(
                CommandId::new(),
                project,
                "Pagination",
                std::path::Path::new("/project"),
            )
            .unwrap();
        let task = TaskId::new();
        let target = hull_core::SeatId::new();
        store
            .with_connection(|connection| {
                connection.execute(
                    "INSERT INTO tasks(id, project_id, title) VALUES (?1, ?2, 'task')",
                    rusqlite::params![task.to_string(), project.to_string()],
                )?;
                for _ in 0..=MAX_DUE_WAKE_PAGE_SIZE {
                    connection.execute(
                        "INSERT INTO wake_intents(id, project_id, task_id, target_seat, state) VALUES (?1, ?2, ?3, ?4, 'pending')",
                        rusqlite::params![
                            WakeId::new().to_string(),
                            project.to_string(),
                            task.to_string(),
                            target.to_string()
                        ],
                    )?;
                }
                Ok(())
            })
            .unwrap();

        let now = Timestamp::now();
        let mut cursor = None;
        let mut collected = Vec::new();
        loop {
            let page = store
                .pending_wakes_due_page(project, now, cursor, MAX_DUE_WAKE_PAGE_SIZE)
                .unwrap();
            assert!(page.wakes.len() <= MAX_DUE_WAKE_PAGE_SIZE);
            collected.extend(page.wakes.into_iter().map(|wake| wake.id));
            let Some(next) = page.next_cursor else {
                break;
            };
            cursor = Some(next);
        }
        collected.sort_unstable();
        collected.dedup();
        assert_eq!(collected.len(), MAX_DUE_WAKE_PAGE_SIZE + 1);
    }
}
