use super::{OptionalExtension, ProjectId, ProjectSeatRecord, SeatId, Store, StoreError};
use super::{params, parse_id, parse_timestamp};

type ProjectSeatRow = (String, String, String, Option<String>, Option<String>);

impl Store {
    /// Reads one seat without enumerating or truncating its project's roster.
    ///
    /// # Errors
    /// Returns `SeatNotFound` if the exact project/seat pair does not exist, or a storage error.
    pub fn project_seat(
        &self,
        project: ProjectId,
        seat: SeatId,
    ) -> Result<ProjectSeatRecord, StoreError> {
        self.with_connection(|connection| {
            let row: Option<ProjectSeatRow> = connection
                .query_row(
                    "SELECT name,role,created_at,pod_id,
                        (SELECT json_extract(payload,'$.event.data.purpose') FROM events
                         WHERE project_id=?1 AND json_extract(payload,'$.event.data.seat')=?2
                         AND json_extract(payload,'$.event.kind') IN ('seat_created','seat_updated')
                         AND json_extract(payload,'$.event.data.purpose') IS NOT NULL
                         ORDER BY cursor DESC LIMIT 1)
                     FROM seats WHERE project_id=?1 AND id=?2",
                    params![project.to_string(), seat.to_string()],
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
            let (name, role, created_at, pod, purpose) = row.ok_or(StoreError::SeatNotFound)?;
            Ok(ProjectSeatRecord {
                id: seat,
                project,
                name,
                role,
                purpose,
                created_at: parse_timestamp(&created_at)?,
                pod: pod.as_deref().map(parse_id).transpose()?,
            })
        })
    }
}
