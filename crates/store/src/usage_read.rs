//! Bounded recorded usage inspection. The journal watermark rejects changed snapshots.

use crate::{Store, StoreError, seat_view::aggregate_usage};
use hull_core::{ProjectId, SeatId, SeatUsage, UsageRecord};
use rusqlite::{OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};

/// Continuation scoped to one project, seat and unchanged project journal.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SeatUsageCursor {
    pub project: ProjectId,
    pub seat: SeatId,
    pub revision: i64,
    pub run: String,
    pub attempt: String,
    pub report_key: String,
}

/// Recorded reports, not a complete per-turn accounting or an invoice.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SeatUsagePage {
    pub project: ProjectId,
    pub seat: SeatId,
    pub revision: i64,
    pub records: Vec<UsageRecord>,
    /// Greatest completed report by the generated run/attempt/report key ordering.
    pub latest_completed: Option<UsageRecord>,
    /// Aggregate usage computed from the same snapshot as this page.
    pub summary: SeatUsage,
    pub next_cursor: Option<SeatUsageCursor>,
}

impl Store {
    /// Reads up to 100 reports in stable key order within one SQLite snapshot.
    /// Any project event between pages invalidates continuation, including usage revisions.
    /// An empty result means no recorded reports, not zero usage.
    ///
    /// # Errors
    /// Rejects foreign seats, invalid bounds/cursors, changed snapshots and storage errors.
    pub fn seat_usage_page(
        &self,
        project: ProjectId,
        seat: SeatId,
        after: Option<&SeatUsageCursor>,
        limit: usize,
    ) -> Result<SeatUsagePage, StoreError> {
        if !(1..=100).contains(&limit)
            || after.is_some_and(|cursor| cursor.project != project || cursor.seat != seat)
        {
            return Err(StoreError::InvalidUsageCursor);
        }
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
            let exists: Option<i64> = transaction
                .query_row(
                    "SELECT 1 FROM seats WHERE project_id=?1 AND id=?2",
                    params![project.to_string(), seat.to_string()],
                    |row| row.get(0),
                )
                .optional()?;
            if exists.is_none() {
                return Err(StoreError::SeatNotFound);
            }
            let revision: i64 = transaction.query_row(
                "SELECT COALESCE(MAX(cursor),0) FROM events WHERE project_id=?1",
                [project.to_string()],
                |row| row.get(0),
            )?;
            if after.is_some_and(|cursor| cursor.revision != revision) {
                return Err(StoreError::StaleUsageCursor);
            }
            let summary = aggregate_usage(&transaction, project, seat)?;
            let latest_completed = transaction
                .query_row(
                    "SELECT u.payload_json FROM usage_records u JOIN runs r ON r.id=u.run_id
                     WHERE r.project_id=?1 AND r.owner_seat=?2
                       AND json_extract(u.payload_json,'$.terminal_reason')='completed'
                     ORDER BY u.run_id DESC,u.attempt_id DESC,u.report_key DESC LIMIT 1",
                    params![project.to_string(), seat.to_string()],
                    |row| row.get::<_, String>(0),
                )
                .optional()?
                .map(|payload| serde_json::from_str::<UsageRecord>(&payload))
                .transpose()?;
            let mut statement = transaction.prepare(
                "SELECT u.payload_json FROM usage_records u JOIN runs r ON r.id=u.run_id
                 WHERE r.project_id=?1 AND r.owner_seat=?2
                 AND (?3 IS NULL OR (u.run_id,u.attempt_id,u.report_key)>(?3,?4,?5))
                 ORDER BY u.run_id,u.attempt_id,u.report_key LIMIT ?6",
            )?;
            let rows = statement.query_map(
                params![
                    project.to_string(),
                    seat.to_string(),
                    after.map(|c| &c.run),
                    after.map(|c| &c.attempt),
                    after.map(|c| &c.report_key),
                    i64::try_from(limit + 1).map_err(|_| StoreError::InvalidUsageCursor)?,
                ],
                |row| row.get::<_, String>(0),
            )?;
            let mut records = Vec::new();
            for row in rows {
                records.push(serde_json::from_str::<UsageRecord>(&row?)?);
            }
            let has_more = records.len() > limit;
            records.truncate(limit);
            let next_cursor = records
                .last()
                .filter(|_| has_more)
                .map(|record| SeatUsageCursor {
                    project,
                    seat,
                    revision,
                    run: record.run.to_string(),
                    attempt: record.attempt.to_string(),
                    report_key: record.report_key.clone(),
                });
            drop(statement);
            transaction.commit()?;
            Ok(SeatUsagePage {
                project,
                seat,
                revision,
                records,
                latest_completed,
                summary,
                next_cursor,
            })
        })
    }
}
