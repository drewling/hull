use super::{OptionalExtension, ProjectId, SeatId, StoreError, Transaction, params};

pub(crate) fn current_human_control_revision(
    transaction: &Transaction<'_>,
    project: ProjectId,
    seat: SeatId,
) -> Result<u64, StoreError> {
    let revision: Option<i64> = transaction
        .query_row(
            "SELECT control_revision FROM human_control_state WHERE project_id=?1 AND seat_id=?2",
            params![project.to_string(), seat.to_string()],
            |row| row.get(0),
        )
        .optional()?;
    revision
        .map(|value| {
            u64::try_from(value)
                .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))
        })
        .transpose()
        .map(|revision| revision.unwrap_or(0))
}
