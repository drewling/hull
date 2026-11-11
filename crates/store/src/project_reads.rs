use super::{
    EventCursor, EventEnvelope, EventPage, ProjectId, QueueItemSnapshot, SnapshotWithCursor, Store,
    StoreError, TaskId, TaskSnapshot, current_cursor, parse_id,
};
use rusqlite::params;

impl Store {
    /// Reads a coherent project snapshot and the event cursor from one `SQLite` transaction.
    ///
    /// # Errors
    ///
    /// Returns an error if the database is unavailable or a persisted record cannot be decoded.
    pub fn snapshot(&self, project: ProjectId) -> Result<SnapshotWithCursor, StoreError> {
        self.with_connection(|connection| {
            let transaction = connection.unchecked_transaction()?;
            let cursor = current_cursor(&transaction)?;
            let mut task_statement = transaction
                .prepare("SELECT id,title FROM tasks WHERE project_id=?1 ORDER BY id")?;
            let task_rows = task_statement.query_map([project.to_string()], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?;
            let mut tasks = Vec::new();
            for row in task_rows {
                let (id, title) = row?;
                let task_id = parse_id::<TaskId>(&id)?;
                let mut queue_statement = transaction.prepare(
                    "SELECT item_id,owner,state FROM tasks WHERE id=?1 AND item_id IS NOT NULL",
                )?;
                let rows = queue_statement.query_map([id], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                    ))
                })?;
                let mut queue_items = Vec::new();
                for row in rows {
                    let (id, owner, state) = row?;
                    queue_items.push(QueueItemSnapshot {
                        id: parse_id(&id)?,
                        task: task_id,
                        owner: parse_id(&owner)?,
                        state,
                    });
                }
                drop(queue_statement);
                tasks.push(TaskSnapshot {
                    id: task_id,
                    title,
                    queue_items,
                });
            }
            drop(task_statement);
            transaction.commit()?;
            Ok(SnapshotWithCursor {
                project,
                cursor,
                tasks,
            })
        })
    }

    /// Reads at most `limit` events strictly after `cursor` for one project.
    ///
    /// # Errors
    ///
    /// Returns an error for an invalid limit/cursor, a database failure, or malformed event data.
    pub fn events_after(
        &self,
        project: ProjectId,
        cursor: EventCursor,
        limit: usize,
    ) -> Result<EventPage, StoreError> {
        if limit == 0 || limit > 10_000 {
            return Err(StoreError::LimitExceeded);
        }
        self.with_connection(|connection| {
            let transaction = connection.unchecked_transaction()?;
            let cursor_value = i64::try_from(cursor.get()).map_err(|source| StoreError::caused(StoreError::LimitExceeded, source))?;
            let limit = i64::try_from(limit).map_err(|source| StoreError::caused(StoreError::LimitExceeded, source))?;
            let events = {
                let mut statement = transaction.prepare("SELECT payload FROM events WHERE project_id=?1 AND cursor>?2 ORDER BY cursor LIMIT ?3")?;
                let rows = statement.query_map(params![project.to_string(), cursor_value, limit], |row| row.get::<_, String>(0))?;
                let mut events = Vec::new();
                for row in rows { events.push(serde_json::from_str(&row?)?); }
                events
            };
            let next_cursor = events.last().map_or(cursor, |event: &EventEnvelope| event.cursor);
            transaction.commit()?;
            Ok(EventPage { events, next_cursor })
        })
    }

    /// Reads one bounded page strictly after `cursor` and no later than `through`.
    /// When fewer than `limit` events remain, `next_cursor` advances to the fixed boundary.
    ///
    /// # Errors
    /// Returns `RevisionConflict` if `through` precedes `cursor` or exceeds the
    /// current project head. Also returns an error for an invalid limit/cursor,
    /// a database failure, or malformed event data.
    pub fn events_after_through(
        &self,
        project: ProjectId,
        cursor: EventCursor,
        through: EventCursor,
        limit: usize,
    ) -> Result<EventPage, StoreError> {
        if limit == 0 || limit > 10_000 {
            return Err(StoreError::LimitExceeded);
        }
        if through < cursor {
            return Err(StoreError::RevisionConflict);
        }
        self.with_connection(|connection| {
            let transaction = connection.unchecked_transaction()?;
            let after = i64::try_from(cursor.get())
                .map_err(|source| StoreError::caused(StoreError::LimitExceeded, source))?;
            let through_value = i64::try_from(through.get())
                .map_err(|source| StoreError::caused(StoreError::LimitExceeded, source))?;
            let head: i64 = transaction.query_row(
                "SELECT COALESCE(MAX(cursor),0) FROM events WHERE project_id=?1",
                [project.to_string()],
                |row| row.get(0),
            )?;
            if through_value > head {
                return Err(StoreError::RevisionConflict);
            }
            let limit_usize = limit;
            let limit = i64::try_from(limit_usize)
                .map_err(|source| StoreError::caused(StoreError::LimitExceeded, source))?;
            let events = {
                let mut statement = transaction.prepare(
                    "SELECT payload FROM events WHERE project_id=?1 AND cursor>?2 AND cursor<=?3 ORDER BY cursor LIMIT ?4",
                )?;
                let rows = statement.query_map(
                    params![project.to_string(), after, through_value, limit],
                    |row| row.get::<_, String>(0),
                )?;
                let mut events = Vec::new();
                for row in rows {
                    events.push(serde_json::from_str(&row?)?);
                }
                events
            };
            let next_cursor = if events.len() < limit_usize {
                through
            } else {
                events.last().map_or(cursor, |event: &EventEnvelope| event.cursor)
            };
            transaction.commit()?;
            Ok(EventPage { events, next_cursor })
        })
    }

    /// Returns the latest event cursor belonging to one project.
    ///
    /// # Errors
    /// Returns a database failure or malformed cursor error.
    pub fn project_event_head(&self, project: ProjectId) -> Result<EventCursor, StoreError> {
        self.with_connection(|connection| {
            let head: i64 = connection.query_row(
                "SELECT COALESCE(MAX(cursor),0) FROM events WHERE project_id=?1",
                [project.to_string()],
                |row| row.get(0),
            )?;
            Ok(EventCursor::new(u64::try_from(head).map_err(|error| {
                StoreError::caused(StoreError::MalformedRecord, error)
            })?))
        })
    }
}
