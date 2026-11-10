//! Mission-scoped recorded usage, including direct and slice work.

use crate::{Store, StoreError, seat_view::UsageAccumulator};
use hull_core::{MissionId, ProjectId, SeatUsage, UsageCoverage, UsageRecord, UsageStatus};
use rusqlite::{OptionalExtension, TransactionBehavior, params};

impl Store {
    /// Aggregates the mission's recorded attempt usage in one consistent snapshot.
    ///
    /// Direct mission work and all its slices are included. Project-only work and other
    /// missions are excluded. Unknown or partial usage is not presented as zero cost.
    ///
    /// # Errors
    /// Returns `MissionNotFound` for an absent or foreign mission, or a storage/decoding error.
    pub fn mission_usage(
        &self,
        project: ProjectId,
        mission: MissionId,
    ) -> Result<SeatUsage, StoreError> {
        self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
            let exists: Option<i64> = transaction.query_row(
                "SELECT 1 FROM missions WHERE project_id=?1 AND id=?2",
                params![project.to_string(), mission.to_string()], |row| row.get(0),
            ).optional()?;
            if exists.is_none() {
                return Err(StoreError::MissionNotFound);
            }
            let attempt_count: i64 = transaction.query_row(
                "SELECT COALESCE(SUM(attempt),0) FROM runs WHERE project_id=?1 AND id IN (SELECT run_id FROM usage_records WHERE json_extract(payload_json, '$.scope.mission')=?2)",
                params![project.to_string(), mission.to_string()], |row| row.get(0),
            )?;
            let attempt_count = usize::try_from(attempt_count)
                .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?;
            if attempt_count == 0 {
                return Ok(SeatUsage {
                    status: UsageStatus::Unknown,
                    token_coverage: UsageCoverage::Unknown,
                    tokens: None,
                    total_tokens: None,
                    cost_coverage: UsageCoverage::Unknown,
                    costs: Vec::new(),
                    catalog_revisions: Vec::new(),
                });
            }
            let mut statement = transaction.prepare(
                "SELECT u.payload_json FROM usage_records u JOIN runs r ON r.id=u.run_id WHERE r.project_id=?1 AND json_extract(u.payload_json, '$.scope.mission')=?2 ORDER BY u.run_id,u.attempt,u.report_key",
            )?;
            let rows = statement.query_map(params![project.to_string(), mission.to_string()], |row| row.get::<_, String>(0))?;
            let mut usage = UsageAccumulator::new();
            let mut has_records = false;
            for row in rows {
                let record: UsageRecord = serde_json::from_str(&row?)?;
                usage.add_record(&record)?;
                has_records = true;
            }
            usage.finish(attempt_count, has_records)
        })
    }
}
