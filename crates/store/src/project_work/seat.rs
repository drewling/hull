use super::{OptionalExtension, ProjectId, SeatId, SeatRecord, Store, StoreError};
use super::{params, parse_id, parse_timestamp};

impl Store {
    /// Reads one seat without enumerating or truncating its project's roster.
    ///
    /// # Errors
    /// Returns `SeatNotFound` if the exact project/seat pair does not exist, or a storage error.
    pub fn project_seat(&self, project: ProjectId, seat: SeatId) -> Result<SeatRecord, StoreError> {
        self.with_connection(|connection| {
            let row: Option<(String, String, String, Option<String>)> = connection
                .query_row(
                    "SELECT name,role,created_at,pod_id FROM seats WHERE project_id=?1 AND id=?2",
                    params![project.to_string(), seat.to_string()],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
                )
                .optional()?;
            let (name, role, created_at, pod) =
                row.ok_or(StoreError::Team(crate::TeamErrorKind::SeatNotFound))?;
            Ok(SeatRecord {
                id: seat,
                project,
                name,
                role,
                created_at: parse_timestamp(&created_at)?,
                pod: pod.as_deref().map(parse_id).transpose()?,
            })
        })
    }
}
