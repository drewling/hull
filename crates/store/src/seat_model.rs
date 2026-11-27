use super::{
    ProjectId, SeatId, SeatModelRoute, SeatModelSelection, Store, StoreError, TransactionBehavior,
};
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde::{Deserialize, Serialize};

type PersistedSelectionRow = (Option<String>, Option<String>, i64, Option<String>);

/// Route selection presented to a fresh Generate admission for transactional validation.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SeatModelAdmission {
    pub expected_revision: u64,
    pub route: SeatModelRoute,
    /// False for a one-command route override. Overrides never consume a pending selection.
    pub apply_pending: bool,
}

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

    /// Requests a route change with last-selection-wins semantics. A busy admitted turn stores
    /// the target as pending; an idle seat stores it as current for its next admission.
    ///
    /// # Errors
    /// Returns an error when the expected revision is stale, the
    /// target is invalid, or the Store cannot persist the selection.
    pub fn request_seat_model_change(
        &self,
        project: impl Into<Option<ProjectId>>,
        seat: SeatId,
        expected_revision: u64,
        target: SeatModelRoute,
    ) -> Result<SeatModelSelection, StoreError> {
        let project = project.into();
        validate_route(&target)?;
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let mut selection = load_selection(&transaction, project, seat)?;
            if selection.revision != expected_revision {
                return Err(StoreError::Command(
                    crate::CommandErrorKind::RevisionConflict,
                ));
            }
            if selection.current.as_ref() == Some(&target) {
                selection.pending = None;
            } else if seat_has_active_work(&transaction, project, seat)? {
                selection.pending = Some(target);
            } else {
                selection.current = Some(target);
                selection.pending = None;
            }
            selection.revision =
                selection
                    .revision
                    .checked_add(1)
                    .ok_or(StoreError::Persistence(
                        crate::PersistenceError::MalformedRecord,
                    ))?;
            selection.pending_failed = false;
            persist_selection(
                &transaction,
                seat,
                selection.revision,
                selection.current.as_ref(),
                selection.pending.as_ref(),
            )?;
            transaction.commit()?;
            Ok(selection)
        })
    }

    /// Marks the matching pending model route failed without replacing the current route.
    ///
    /// Runtime calls this after observing that the pending route is unavailable. The revision is
    /// checked inside the write transaction so a newer selection wins. `Ok(None)` means the
    /// observation became stale or the seat is still active.
    ///
    /// # Errors
    ///
    /// Returns an error if the seat is absent or the database transaction fails.
    pub fn fail_pending_seat_model_change(
        &self,
        project: impl Into<Option<ProjectId>>,
        seat: SeatId,
        expected_revision: u64,
    ) -> Result<Option<SeatModelSelection>, StoreError> {
        let project = project.into();
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let mut selection = load_selection(&transaction, project, seat)?;
            if selection.revision != expected_revision
                || selection.pending.is_none()
                || selection.pending_failed
                || seat_has_active_work(&transaction, project, seat)?
            {
                transaction.commit()?;
                return Ok(None);
            }
            selection.revision =
                selection
                    .revision
                    .checked_add(1)
                    .ok_or(StoreError::Persistence(
                        crate::PersistenceError::MalformedRecord,
                    ))?;
            selection.pending_failed = true;
            transaction.execute(
                "UPDATE seats SET model_route_revision=?2,model_route_outcome='failed' WHERE id=?1",
                params![
                    seat.to_string(),
                    i64::try_from(selection.revision).map_err(|source| StoreError::caused(
                        StoreError::Persistence(crate::PersistenceError::MalformedRecord),
                        source
                    ))?,
                ],
            )?;
            transaction.commit()?;
            Ok(Some(selection))
        })
    }
}

fn load_selection(
    connection: &Connection,
    project: Option<ProjectId>,
    seat: SeatId,
) -> Result<SeatModelSelection, StoreError> {
    let row: Option<PersistedSelectionRow> = connection
        .query_row(
            "SELECT model_route_current_json,model_route_pending_json,model_route_revision,model_route_outcome
             FROM seats WHERE project_id IS ?1 AND id=?2",
            params![project.map(|id| id.to_string()), seat.to_string()],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .optional()?;
    let Some((current, pending, revision, outcome)) = row else {
        return Err(StoreError::Team(crate::TeamErrorKind::SeatNotFound));
    };
    let current: Option<SeatModelRoute> = current
        .map(|json| serde_json::from_str(&json))
        .transpose()?;
    let pending: Option<SeatModelRoute> = pending
        .map(|json| serde_json::from_str(&json))
        .transpose()?;
    if let Some(route) = current.as_ref() {
        validate_route(route)?;
    }
    if let Some(route) = pending.as_ref() {
        validate_route(route)?;
    }
    Ok(SeatModelSelection {
        project,
        seat,
        revision: u64::try_from(revision).map_err(|source| {
            StoreError::caused(
                StoreError::Persistence(crate::PersistenceError::MalformedRecord),
                source,
            )
        })?,
        current,
        pending,
        pending_failed: match outcome.as_deref() {
            None | Some("applied" | "pending" | "superseded" | "cleared") => false,
            Some("failed") => true,
            Some(_) => {
                return Err(StoreError::Persistence(
                    crate::PersistenceError::MalformedRecord,
                ));
            }
        },
    })
}

pub(super) fn validate_and_apply_admission(
    transaction: &Transaction<'_>,
    project: Option<ProjectId>,
    seat: SeatId,
    admission: &SeatModelAdmission,
) -> Result<(), StoreError> {
    validate_route(&admission.route)?;
    let selection = load_selection(transaction, project, seat)?;
    if selection.revision != admission.expected_revision {
        return Err(StoreError::Command(
            crate::CommandErrorKind::RevisionConflict,
        ));
    }
    if !admission.apply_pending {
        return Ok(());
    }
    if selection.pending_failed && selection.pending.is_some() {
        if selection.current.is_some() {
            return Err(StoreError::Command(
                crate::CommandErrorKind::RevisionConflict,
            ));
        }
        let revision = selection
            .revision
            .checked_add(1)
            .ok_or(StoreError::Persistence(
                crate::PersistenceError::MalformedRecord,
            ))?;
        transaction.execute(
            "UPDATE seats SET model_route_current_json=?2,model_route_revision=?3 WHERE id=?1",
            params![
                seat.to_string(),
                serde_json::to_string(&admission.route)?,
                i64::try_from(revision).map_err(|source| StoreError::caused(
                    StoreError::Persistence(crate::PersistenceError::MalformedRecord),
                    source
                ))?,
            ],
        )?;
        return Ok(());
    }
    let selected = match (&selection.pending, &selection.current) {
        (Some(pending), _) if pending == &admission.route => pending,
        (None, None) => &admission.route,
        (None, Some(current)) if current == &admission.route => return Ok(()),
        _ => {
            return Err(StoreError::Command(
                crate::CommandErrorKind::RevisionConflict,
            ));
        }
    };
    let revision = selection
        .revision
        .checked_add(1)
        .ok_or(StoreError::Persistence(
            crate::PersistenceError::MalformedRecord,
        ))?;
    persist_selection(transaction, seat, revision, Some(selected), None)?;
    Ok(())
}

fn validate_route(route: &SeatModelRoute) -> Result<(), StoreError> {
    SeatModelRoute::new(route.route_id.clone())
        .map(|_| ())
        .map_err(|_| {
            StoreError::Team(crate::TeamErrorKind::InvalidSeatInput(
                crate::SeatInputKind::ModelRoute,
            ))
        })
}

pub(super) fn seat_has_active_work(
    transaction: &Transaction<'_>,
    project: Option<ProjectId>,
    seat: SeatId,
) -> Result<bool, StoreError> {
    transaction
        .query_row(
            "SELECT EXISTS(
                 SELECT 1 FROM runs WHERE project_id IS ?1 AND seat_id=?2 AND state='running'
             )",
            params![project.map(|id| id.to_string()), seat.to_string()],
            |row| row.get(0),
        )
        .map_err(StoreError::from)
}

pub(super) fn persist_selection(
    transaction: &Transaction<'_>,
    seat: SeatId,
    revision: u64,
    current: Option<&SeatModelRoute>,
    pending: Option<&SeatModelRoute>,
) -> Result<(), StoreError> {
    let current_json = current.map(serde_json::to_string).transpose()?;
    let pending_json = pending.map(serde_json::to_string).transpose()?;
    transaction.execute(
        "UPDATE seats SET model_route_current_json=?2,model_route_pending_json=?3,
         model_route_revision=?4,model_route_outcome=NULL WHERE id=?1",
        params![
            seat.to_string(),
            current_json,
            pending_json,
            i64::try_from(revision).map_err(|source| StoreError::caused(
                StoreError::Persistence(crate::PersistenceError::MalformedRecord),
                source
            ))?,
        ],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests;
