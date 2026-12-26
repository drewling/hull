use super::{ProjectId, SeatId, SeatModelRoute, SeatModelSelection, Store, StoreError};
use rusqlite::{Connection, OptionalExtension, params};

impl Store {
    /// Reads the durable model selection for a seat. An absent selection means unselected.
    ///
    /// # Errors
    /// Returns `SeatNotFound` when the project does not contain the requested seat, or a database
    /// and decoding error when the persisted selection cannot be read.
    pub fn seat_model_selection(
        &self,
        project: impl Into<Option<ProjectId>>,
        seat: SeatId,
    ) -> Result<SeatModelSelection, StoreError> {
        let project = project.into();
        self.with_connection(|connection| load_selection(connection, project, seat))
    }

    /// Saves the seat's route, last write wins. A running turn keeps the route it started with;
    /// the next turn reads the saved one.
    ///
    /// # Errors
    /// Returns an error when the target is invalid or the seat is absent.
    pub fn set_seat_model(
        &self,
        project: impl Into<Option<ProjectId>>,
        seat: SeatId,
        target: SeatModelRoute,
    ) -> Result<SeatModelSelection, StoreError> {
        let project = project.into();
        validate_route(&target)?;
        self.with_connection(|connection| {
            persist_route(connection, project, seat, &target)?;
            load_selection(connection, project, seat)
        })
    }
}

fn load_selection(
    connection: &Connection,
    project: Option<ProjectId>,
    seat: SeatId,
) -> Result<SeatModelSelection, StoreError> {
    let row: Option<Option<String>> = connection
        .query_row(
            "SELECT model_route_current_json FROM seats WHERE project_id IS ?1 AND id=?2",
            params![project.map(|id| id.to_string()), seat.to_string()],
            |row| row.get(0),
        )
        .optional()?;
    let Some(current) = row else {
        return Err(StoreError::Team(crate::TeamErrorKind::SeatNotFound));
    };
    let current: Option<SeatModelRoute> = current
        .map(|json| serde_json::from_str(&json))
        .transpose()?;
    if let Some(route) = current.as_ref() {
        validate_route(route)?;
    }
    Ok(SeatModelSelection {
        project,
        seat,
        current,
    })
}

/// The saved JSON of a new seat's model, with its effort and speed.
pub(super) fn route_json(route: Option<&SeatModelRoute>) -> Result<Option<String>, StoreError> {
    route
        .map(|route| {
            validate_route(route)?;
            serde_json::to_string(route).map_err(StoreError::from)
        })
        .transpose()
}

pub(super) fn validate_route(route: &SeatModelRoute) -> Result<(), StoreError> {
    route.validate().map_err(|_| {
        StoreError::Team(crate::TeamErrorKind::InvalidSeatInput(
            crate::SeatInputKind::ModelRoute,
        ))
    })
}

pub(super) fn persist_route(
    connection: &Connection,
    project: Option<ProjectId>,
    seat: SeatId,
    route: &SeatModelRoute,
) -> Result<(), StoreError> {
    let changed = connection.execute(
        "UPDATE seats SET
            context_reading_after=CASE WHEN model_route_current_json IS NOT NULL
                    AND (json_extract(model_route_current_json,'$.account') IS NOT json_extract(?3,'$.account')
                    OR json_extract(model_route_current_json,'$.model') IS NOT json_extract(?3,'$.model'))
                THEN (SELECT COALESCE(MAX(id),0) FROM usage)
                ELSE context_reading_after END,
            model_route_current_json=?3 WHERE project_id IS ?1 AND id=?2",
        params![
            project.map(|id| id.to_string()),
            seat.to_string(),
            serde_json::to_string(route)?
        ],
    )?;
    if changed == 0 {
        return Err(StoreError::Team(crate::TeamErrorKind::SeatNotFound));
    }
    Ok(())
}

#[cfg(test)]
mod tests;
