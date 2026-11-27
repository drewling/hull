use super::{
    MAX_SEAT_VIEW_LIMIT, ProjectId, RunId, SeatId, Store, StoreError, TaskId, Timestamp,
    TransactionBehavior, params, parse_id,
};

#[cfg(test)]
mod tests;

/// One seat and its persisted running row, not a claim of live Runtime execution.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ActiveWorkSeat {
    pub seat: SeatId,
    pub running: Option<(RunId, TaskId)>,
}

/// A complete bounded Store observation of seats and their persisted running rows.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ActiveWorkSeatSnapshot {
    pub project: ProjectId,
    pub observed_at: Timestamp,
    pub seats: Vec<ActiveWorkSeat>,
}

impl Store {
    /// Reads only identities needed for the active-work tool's seat observation.
    ///
    /// # Errors
    /// Returns an error for a missing project, more than 500 seats, malformed identifiers,
    /// or a database failure. A persisted running row does not prove live execution.
    pub fn active_work_seats(
        &self,
        project: ProjectId,
    ) -> Result<ActiveWorkSeatSnapshot, StoreError> {
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
            crate::validate_project_exists(&transaction, project)?;
            let observed_at = Timestamp::now();
            let rows = {
                let mut statement = transaction.prepare(
                    "SELECT CASE WHEN octet_length(s.id)<=64 THEN s.id END,
                            r.rowid IS NOT NULL,
                            CASE WHEN octet_length(r.id)<=64 THEN r.id END,
                            CASE WHEN octet_length(r.task_id)<=64 THEN r.task_id END,
                            t.rowid IS NOT NULL
                       FROM seats s LEFT JOIN runs r
                         ON r.seat_id=s.id AND r.project_id=s.project_id AND r.state='running'
                       LEFT JOIN tasks t ON t.id=r.task_id AND t.project_id=s.project_id
                      WHERE s.project_id=?1 ORDER BY s.created_at,s.id LIMIT 501",
                )?;
                let rows = statement.query_map(params![project.to_string()], |row| {
                    Ok((
                        row.get::<_, Option<String>>(0)?,
                        row.get::<_, bool>(1)?,
                        row.get::<_, Option<String>>(2)?,
                        row.get::<_, Option<String>>(3)?,
                        row.get::<_, bool>(4)?,
                    ))
                })?;
                rows.collect::<Result<Vec<_>, _>>()?
            };
            if rows.len() > MAX_SEAT_VIEW_LIMIT {
                return Err(StoreError::Read(crate::ReadErrorKind::LimitExceeded));
            }
            let seats = rows
                .into_iter()
                .map(|(seat, has_run, run, task, has_task)| {
                    let seat = parse_id::<SeatId>(seat.as_deref().ok_or(
                        StoreError::Persistence(crate::PersistenceError::MalformedRecord),
                    )?)?;
                    let running = if has_run {
                        if !has_task {
                            return Err(StoreError::Persistence(
                                crate::PersistenceError::MalformedRecord,
                            ));
                        }
                        Some((
                            parse_id::<RunId>(run.as_deref().ok_or(StoreError::Persistence(
                                crate::PersistenceError::MalformedRecord,
                            ))?)?,
                            parse_id::<TaskId>(task.as_deref().ok_or(StoreError::Persistence(
                                crate::PersistenceError::MalformedRecord,
                            ))?)?,
                        ))
                    } else {
                        None
                    };
                    Ok(ActiveWorkSeat { seat, running })
                })
                .collect::<Result<Vec<_>, StoreError>>()?;
            transaction.commit()?;
            Ok(ActiveWorkSeatSnapshot {
                project,
                observed_at,
                seats,
            })
        })
    }
}
