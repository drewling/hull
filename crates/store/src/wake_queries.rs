use super::{
    ProjectId, Store, StoreError, Timestamp, WakeIntent, WakeState, parse_id, parse_timestamp,
    parse_wake_failure, parse_wake_state, parse_wake_stop_reason,
};
use rusqlite::params;

impl Store {
    /// Lists undelivered wake intents for a project in insertion order.
    ///
    /// # Errors
    ///
    /// Returns an error if the database is unavailable or a persisted wake is malformed.
    pub fn pending_wakes(&self, project: ProjectId) -> Result<Vec<WakeIntent>, StoreError> {
        self.with_connection(|connection| {
            let mut statement = connection.prepare("SELECT id,project_id,task_id,target_seat,state,attempts,revision,next_attempt_at,last_failure,stop_reason FROM wake_intents WHERE project_id=?1 AND state='pending' AND stop_reason IS NULL ORDER BY rowid")?;
            let rows = statement.query_map([project.to_string()], |row| Ok((row.get::<_,String>(0)?,row.get::<_,String>(1)?,row.get::<_,String>(2)?,row.get::<_,String>(3)?,row.get::<_,String>(4)?,row.get::<_,i64>(5)?,row.get::<_,i64>(6)?,row.get::<_,Option<String>>(7)?,row.get::<_,Option<String>>(8)?,row.get::<_,Option<String>>(9)?)))?;
            let mut wakes = Vec::new();
            for row in rows {
                let (id, project, task, target, state, attempts, revision, next_attempt_at, last_failure, stop_reason) = row?;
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
                "SELECT id,project_id,task_id,target_seat,state,attempts,revision,next_attempt_at,last_failure,stop_reason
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
                    ))
                },
            )?;
            let mut wakes = Vec::new();
            for row in rows {
                if wakes.len() == limit {
                    return Err(StoreError::LimitExceeded);
                }
                let (id, project, task, target, state, attempts, revision, next_attempt_at, last_failure, stop_reason) = row?;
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
                "SELECT id,project_id,task_id,target_seat,state,attempts,revision,next_attempt_at,last_failure,stop_reason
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
                    ))
                },
            )?;
            let mut wakes = Vec::new();
            for row in rows {
                let (id, project, task, target, state, attempts, revision, next_attempt_at, last_failure, stop_reason) = row?;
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
                });
            }
            Ok(wakes)
        })
    }
}
