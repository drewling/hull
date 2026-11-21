use super::{
    ProjectId, Store, StoreError, Timestamp, WakeId, WakeIntent, WakeState, parse_id,
    parse_timestamp, parse_wake_failure, parse_wake_state, parse_wake_stop_reason,
};
use hull_core::{DecisionId, RunId, SeatId, WakeTarget};
use rusqlite::{Row, params};

/// Maximum number of due wake intents returned by one bounded query.
pub const MAX_DUE_WAKE_PAGE_SIZE: usize = 500;

/// One stable-key page of due wake intents.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DueWakePage {
    pub wakes: Vec<WakeIntent>,
    /// Resume after this wake to read the next page, or `None` when the scan is complete.
    pub next_cursor: Option<WakeId>,
}

fn read_wake(row: &Row<'_>) -> Result<WakeIntent, StoreError> {
    let project: Option<String> = row.get(1)?;
    let task: Option<String> = row.get(2)?;
    let seat: SeatId = parse_id(&row.get::<_, String>(3)?)?;
    let source_run: Option<String> = row.get(12)?;
    let target = match (project, task, source_run) {
        (Some(project), Some(task), _) => WakeTarget::Project {
            project: parse_id(&project)?,
            task: parse_id(&task)?,
            seat,
        },
        (Some(project), None, Some(run)) => WakeTarget::ProjectChat {
            project: parse_id(&project)?,
            source_run: parse_id::<RunId>(&run)?,
            seat,
        },
        (None, None, Some(run)) => WakeTarget::Host {
            source_run: parse_id::<RunId>(&run)?,
            seat,
        },
        _ => return Err(StoreError::MalformedRecord),
    };
    let stop_reason = row
        .get::<_, Option<String>>(9)?
        .map(|value| parse_wake_stop_reason(&value))
        .transpose()?;
    Ok(WakeIntent {
        id: parse_id(&row.get::<_, String>(0)?)?,
        target,
        decision: row
            .get::<_, Option<String>>(11)?
            .map(|value| parse_id::<DecisionId>(&value))
            .transpose()?,
        state: if stop_reason.is_some() {
            WakeState::Stopped
        } else {
            parse_wake_state(&row.get::<_, String>(4)?)?
        },
        attempts: u32::try_from(row.get::<_, i64>(5)?)
            .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
        revision: u64::try_from(row.get::<_, i64>(6)?)
            .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
        next_attempt_at: row
            .get::<_, Option<String>>(7)?
            .map(|value| parse_timestamp(&value))
            .transpose()?,
        last_failure: row
            .get::<_, Option<String>>(8)?
            .map(|value| parse_wake_failure(&value))
            .transpose()?,
        stop_reason,
        continuation_context: row.get(10)?,
    })
}

impl Store {
    /// Reads one page of project wakes ordered by durable wake ID.
    ///
    /// # Errors
    /// Returns an error for invalid bounds, a foreign cursor, or persistence failure.
    pub fn pending_wakes_due_page(
        &self,
        project: ProjectId,
        now: Timestamp,
        after: Option<WakeId>,
        limit: usize,
    ) -> Result<DueWakePage, StoreError> {
        self.pending_due_page(Some(project), now, after, limit)
    }

    /// Reads one page of project-free decision continuation wakes.
    ///
    /// # Errors
    /// Returns an error for invalid bounds, a foreign cursor, or persistence failure.
    pub fn pending_host_wakes_due_page(
        &self,
        now: Timestamp,
        after: Option<WakeId>,
        limit: usize,
    ) -> Result<DueWakePage, StoreError> {
        self.pending_due_page(None, now, after, limit)
    }

    fn pending_due_page(
        &self,
        project: Option<ProjectId>,
        now: Timestamp,
        after: Option<WakeId>,
        limit: usize,
    ) -> Result<DueWakePage, StoreError> {
        if limit == 0 || limit > MAX_DUE_WAKE_PAGE_SIZE {
            return Err(StoreError::LimitExceeded);
        }
        self.with_connection(|connection| {
            let project = project.map(|id| id.to_string());
            if let Some(cursor) = after {
                let exists: bool = connection.query_row(
                    "SELECT EXISTS(SELECT 1 FROM wake_intents WHERE id=?1 AND project_id IS ?2)",
                    params![cursor.to_string(), project], |row| row.get(0),
                )?;
                if !exists { return Err(StoreError::InvalidCursor); }
            }
            let mut statement = connection.prepare(
                "SELECT id,project_id,task_id,target_seat,state,attempts,revision,next_attempt_at,last_failure,stop_reason,continuation_context,decision_id,source_run_id
                 FROM wake_intents WHERE project_id IS ?1 AND state='pending' AND stop_reason IS NULL
                 AND (next_attempt_at IS NULL OR next_attempt_at<=?2)
                 AND (?3 IS NULL OR id>?3) ORDER BY id LIMIT ?4",
            )?;
            let mut rows = statement.query(params![project, now.to_string(), after.map(|id| id.to_string()), i64::try_from(limit + 1).map_err(|_| StoreError::LimitExceeded)?])?;
            let mut wakes = Vec::new();
            while let Some(row) = rows.next()? { wakes.push(read_wake(row)?); }
            let next_cursor = if wakes.len() > limit { wakes.get(limit - 1).map(|wake| wake.id) } else { None };
            wakes.truncate(limit);
            Ok(DueWakePage { wakes, next_cursor })
        })
    }

    /// Lists undelivered wake intents for a project in insertion order.
    ///
    /// # Errors
    /// Returns an error if the database is unavailable or a persisted wake is malformed.
    pub fn pending_wakes(&self, project: ProjectId) -> Result<Vec<WakeIntent>, StoreError> {
        self.with_connection(|connection| {
            let mut statement = connection.prepare("SELECT id,project_id,task_id,target_seat,state,attempts,revision,next_attempt_at,last_failure,stop_reason,continuation_context,decision_id,source_run_id FROM wake_intents WHERE project_id=?1 AND state='pending' AND stop_reason IS NULL ORDER BY rowid")?;
            let mut rows = statement.query([project.to_string()])?;
            let mut wakes = Vec::new();
            while let Some(row) = rows.next()? { wakes.push(read_wake(row)?); }
            Ok(wakes)
        })
    }

    /// Returns pending, delivered, and stopped wake history for a project, bounded by `limit`.
    ///
    /// # Errors
    /// Returns an error for invalid limits, malformed records or persistence failure.
    pub fn wake_history(
        &self,
        project: ProjectId,
        limit: usize,
    ) -> Result<Vec<WakeIntent>, StoreError> {
        if limit == 0 || limit > 10_000 {
            return Err(StoreError::LimitExceeded);
        }
        self.with_connection(|connection| {
            let mut statement = connection.prepare("SELECT id,project_id,task_id,target_seat,state,attempts,revision,next_attempt_at,last_failure,stop_reason,continuation_context,decision_id,source_run_id FROM wake_intents WHERE project_id=?1 ORDER BY rowid LIMIT ?2")?;
            let mut rows = statement.query(params![project.to_string(), i64::try_from(limit + 1).map_err(|_| StoreError::LimitExceeded)?])?;
            let mut wakes = Vec::new();
            while let Some(row) = rows.next()? {
                if wakes.len() == limit { return Err(StoreError::LimitExceeded); }
                wakes.push(read_wake(row)?);
            }
            Ok(wakes)
        })
    }

    /// Returns due pending project wakes in insertion order.
    ///
    /// # Errors
    /// Returns an error for invalid limits, malformed records or persistence failure.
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
            let mut statement = connection.prepare("SELECT id,project_id,task_id,target_seat,state,attempts,revision,next_attempt_at,last_failure,stop_reason,continuation_context,decision_id,source_run_id FROM wake_intents WHERE project_id=?1 AND state='pending' AND stop_reason IS NULL AND (next_attempt_at IS NULL OR next_attempt_at<=?2) ORDER BY rowid LIMIT ?3")?;
            let mut rows = statement.query(params![project.to_string(), now.to_string(), i64::try_from(limit + 1).map_err(|_| StoreError::LimitExceeded)?])?;
            let mut wakes = Vec::new();
            while let Some(row) = rows.next()? {
                if wakes.len() == limit { return Err(StoreError::LimitExceeded); }
                wakes.push(read_wake(row)?);
            }
            Ok(wakes)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hull_core::TaskId;

    #[test]
    fn due_wake_pages_are_project_scoped_and_reach_later_rows() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(directory.path().join("store.sqlite")).unwrap();
        let project = ProjectId::new();
        store
            .create_project(project, "Pagination", std::path::Path::new("/project"))
            .unwrap();
        let task = TaskId::new();
        let target = hull_core::SeatId::new();
        let cursor_project = ProjectId::new();
        store
            .create_project(
                cursor_project,
                "Cursor owner",
                std::path::Path::new("/cursor-owner"),
            )
            .unwrap();
        let cursor_task = TaskId::new();
        let foreign_cursor = WakeId::new();
        store.with_connection(|connection| {
            connection.execute("INSERT INTO tasks(id, project_id, title) VALUES (?1, ?2, 'task')", rusqlite::params![task.to_string(), project.to_string()])?;
            connection.execute("INSERT INTO tasks(id, project_id, title) VALUES (?1, ?2, 'task')", rusqlite::params![cursor_task.to_string(), cursor_project.to_string()])?;
            for _ in 0..=MAX_DUE_WAKE_PAGE_SIZE {
                connection.execute("INSERT INTO wake_intents(id, project_id, task_id, target_seat, state) VALUES (?1, ?2, ?3, ?4, 'pending')", rusqlite::params![WakeId::new().to_string(), project.to_string(), task.to_string(), target.to_string()])?;
            }
            connection.execute("INSERT INTO wake_intents(id, project_id, task_id, target_seat, state) VALUES (?1, ?2, ?3, ?4, 'pending')", rusqlite::params![foreign_cursor.to_string(), cursor_project.to_string(), cursor_task.to_string(), target.to_string()])?;
            Ok(())
        }).unwrap();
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
        assert!(matches!(
            store.pending_wakes_due_page(project, now, Some(foreign_cursor), 1),
            Err(StoreError::InvalidCursor)
        ));
    }
}
