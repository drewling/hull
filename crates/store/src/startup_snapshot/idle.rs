use super::{
    check_projection_limit, ensure_project_exists, loaders::load_seats, parse_generation,
    parse_unsigned,
};
use crate::{
    EventCursor, HumanControlLeaseRecord, ProjectId, SeatLifecycleRecord, Store, StoreError,
    Timestamp, current_cursor, parse_id, parse_seat_lifecycle_state, parse_timestamp,
};
use rusqlite::{OptionalExtension, Transaction, params};

/// Complete, seat-scoped inputs for one idle decision, read from a single SQLite snapshot.
///
/// Historical runs and attempts are not returned. Their active-state contribution is counted
/// directly in SQLite, so old completed history does not make idle reconciliation hit the
/// project-wide [`super::StartupSnapshot`] materialization limit.
#[derive(Clone, Debug, PartialEq)]
pub struct SeatIdleSnapshot {
    pub cursor: EventCursor,
    pub seat: Option<SeatLifecycleRecord>,
    pub human_control_lease: Option<HumanControlLeaseRecord>,
    pub running_runs: usize,
    pub running_attempts: usize,
    pub unsettled_effects: usize,
    pub pending_obligations: usize,
    pub eligible_wakes: usize,
}

impl Store {
    /// Reads the current seat lifecycle rows without loading historical runs, attempts, or events.
    ///
    /// This is suitable for callers that only need to enumerate seats for per-seat reconciliation.
    /// It returns the complete bounded roster or `LimitExceeded`, never a partial list.
    ///
    /// # Errors
    /// Returns an error for an invalid bound, a missing project, an oversized roster, or a failed
    /// query or lifecycle record decode.
    pub fn seat_lifecycle_records(
        &self,
        project: ProjectId,
        max_records: usize,
    ) -> Result<Vec<SeatLifecycleRecord>, StoreError> {
        if max_records == 0 || max_records > 10_000 {
            return Err(StoreError::LimitExceeded);
        }
        let query_limit = i64::try_from(max_records + 1)
            .map_err(|source| StoreError::caused(StoreError::LimitExceeded, source))?;
        self.with_connection(|connection| {
            let transaction = connection.unchecked_transaction()?;
            let project_text = project.to_string();
            ensure_project_exists(&transaction, &project_text)?;
            let seats = load_seats(
                &transaction,
                project,
                &project_text,
                query_limit,
                max_records,
            )?;
            transaction.commit()?;
            Ok(seats)
        })
    }

    /// Reads only the state needed to decide whether one seat may become idle.
    ///
    /// The lifecycle row, control revision, blocker counts, and event cursor come from one SQLite
    /// read transaction. `max_records` bounds the relevant seat-scoped projection, not the
    /// project's completed run/attempt history. No partial result is returned when the active
    /// projection exceeds the bound.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::ProjectNotFound`] for an unknown project,
    /// [`StoreError::LimitExceeded`] for an invalid bound or oversized active projection, and a
    /// database or malformed-record error when persisted state cannot be read safely.
    pub fn seat_idle_snapshot(
        &self,
        project: ProjectId,
        seat: hull_core::SeatId,
        now: Timestamp,
        max_records: usize,
    ) -> Result<SeatIdleSnapshot, StoreError> {
        if max_records == 0 || max_records > 10_000 {
            return Err(StoreError::LimitExceeded);
        }
        self.with_connection(|connection| {
            let transaction = connection.unchecked_transaction()?;
            let project_text = project.to_string();
            let seat_text = seat.to_string();
            ensure_project_exists(&transaction, &project_text)?;
            let cursor = current_cursor(&transaction)?;
            let seat_record = load_idle_seat_record(&transaction, project, &project_text, &seat_text)?;
            let human_control_lease = load_idle_control_record(
                &transaction,
                project,
                &project_text,
                &seat_text,
            )?;
            let now_text = now.as_utc().to_rfc3339();
            let running_runs = count_rows(
                &transaction,
                "SELECT COUNT(*) FROM runs WHERE project_id=?1 AND owner_seat=?2 AND state='running'",
                params![project_text, seat_text],
            )?;
            let running_attempts = count_rows(
                &transaction,
                "SELECT COUNT(*) FROM attempts a JOIN runs r ON r.id=a.run_id
                 WHERE r.project_id=?1 AND a.owner_seat=?2 AND a.state='running'",
                params![project_text, seat_text],
            )?;
            let unsettled_effects = count_rows(
                &transaction,
                "SELECT COUNT(*) FROM effects e JOIN runs r ON r.id=e.run_id
                 WHERE r.project_id=?1 AND r.owner_seat=?2
                   AND e.state IN ('intent','dispatched','unknown')",
                params![project_text, seat_text],
            )?;
            let pending_obligations = count_rows(
                &transaction,
                "SELECT COUNT(*) FROM queue_items q JOIN tasks t ON t.id=q.task_id
                 WHERE t.project_id=?1 AND q.owner=?2 AND q.state='pending'",
                params![project_text, seat_text],
            )?;
            let eligible_wakes = count_rows(
                &transaction,
                "SELECT COUNT(*) FROM wake_intents
                 WHERE project_id=?1 AND target_seat=?2 AND state='pending' AND stop_reason IS NULL
                   AND (next_attempt_at IS NULL OR next_attempt_at<=?3)",
                params![project_text, seat_text, now_text],
            )?;
            let relevant_records = [
                running_runs,
                running_attempts,
                unsettled_effects,
                pending_obligations,
                eligible_wakes,
                usize::from(seat_record.is_some()),
                usize::from(human_control_lease.is_some()),
            ]
            .into_iter()
            .fold(0_usize, usize::saturating_add);
            check_projection_limit(relevant_records, max_records)?;
            transaction.commit()?;
            Ok(SeatIdleSnapshot {
                cursor,
                seat: seat_record,
                human_control_lease,
                running_runs,
                running_attempts,
                unsettled_effects,
                pending_obligations,
                eligible_wakes,
            })
        })
    }
}

fn load_idle_seat_record(
    transaction: &Transaction<'_>,
    project: ProjectId,
    project_text: &str,
    seat_text: &str,
) -> Result<Option<SeatLifecycleRecord>, StoreError> {
    let row: Option<(String, String, String, String, i64)> = transaction
        .query_row(
            "SELECT seat_id,state,last_activity_utc,source_revision,revision
             FROM seat_lifecycle WHERE project_id=?1 AND seat_id=?2",
            params![project_text, seat_text],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                ))
            },
        )
        .optional()?;
    row.map(|(seat, state, activity, source_revision, revision)| {
        Ok(SeatLifecycleRecord {
            project,
            seat: parse_id(&seat)?,
            state: parse_seat_lifecycle_state(&state)?,
            last_activity_utc: parse_timestamp(&activity)?,
            source_revision: serde_json::from_str(&source_revision)?,
            revision: parse_unsigned(revision)?,
        })
    })
    .transpose()
}

fn load_idle_control_record(
    transaction: &Transaction<'_>,
    project: ProjectId,
    project_text: &str,
    seat_text: &str,
) -> Result<Option<HumanControlLeaseRecord>, StoreError> {
    let row: Option<(String, Option<i64>, i64, Option<String>)> = transaction
        .query_row(
            "SELECT seat_id,generation,control_revision,expires_at FROM human_control_state
             WHERE project_id=?1 AND seat_id=?2",
            params![project_text, seat_text],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .optional()?;
    row.map(|(seat, generation, control_revision, expiry)| {
        let expires_at = expiry.map(|value| parse_timestamp(&value)).transpose()?;
        Ok(HumanControlLeaseRecord {
            project,
            seat: parse_id(&seat)?,
            generation: generation.map(parse_generation).transpose()?,
            control_revision: parse_unsigned(control_revision)?,
            revoked: expires_at.is_none(),
            expires_at,
        })
    })
    .transpose()
}

fn count_rows<P: rusqlite::Params>(
    transaction: &Transaction<'_>,
    sql: &str,
    parameters: P,
) -> Result<usize, StoreError> {
    let count: i64 = transaction.query_row(sql, parameters, |row| row.get(0))?;
    usize::try_from(count).map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))
}
