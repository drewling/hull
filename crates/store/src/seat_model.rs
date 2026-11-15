use super::{
    CommandId, ProjectId, SeatId, SeatModelRoute, SeatModelSelection, SeatModelSelectionOutcome,
    SeatModelTarget, Store, StoreError, TransactionBehavior,
};
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde::{Deserialize, Serialize};

type PersistedSelectionRow = (Option<String>, Option<String>, i64, Option<String>);

/// Route selection presented to a fresh Generate admission for transactional validation.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SeatModelAdmission {
    pub expected_revision: u64,
    pub route: SeatModelRoute,
    /// Saved intent that resolved to `route` in the same Runtime registry snapshot.
    pub target: SeatModelTarget,
    /// False for a one-command route override. Overrides never consume a pending selection.
    pub apply_pending: bool,
}

impl Store {
    /// Reads the durable model selection for a seat. An absent row means the host default is used.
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

    /// Pins an unselected seat to a configured route without overwriting an explicit choice.
    ///
    /// # Errors
    /// Returns an error for an invalid route, missing seat, or persistence failure.
    pub fn pin_default_seat_model(
        &self,
        project: impl Into<Option<ProjectId>>,
        seat: SeatId,
        route: &SeatModelRoute,
    ) -> Result<SeatModelSelection, StoreError> {
        let project = project.into();
        validate_route(route)?;
        self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let mut selection = load_selection(&transaction, project, seat)?;
            let implicit_current = selection.current == SeatModelTarget::HostDefault;
            let implicit_pending = selection.pending.as_ref() == Some(&SeatModelTarget::HostDefault);
            if implicit_current || implicit_pending {
                let target = SeatModelTarget::Explicit(route.clone());
                if implicit_current { selection.current = target.clone(); }
                if implicit_pending { selection.pending = Some(target); }
                selection.revision = selection.revision.checked_add(1).ok_or(StoreError::MalformedRecord)?;
                transaction.execute(
                    "UPDATE seats SET model_route_current_json=?3,model_route_pending_json=?4,model_route_revision=?5 WHERE project_id IS ?1 AND id=?2",
                    params![project.map(|id| id.to_string()), seat.to_string(), serde_json::to_string(&selection.current)?, selection.pending.as_ref().map(serde_json::to_string).transpose()?, i64::try_from(selection.revision).map_err(|_| StoreError::MalformedRecord)?],
                )?;
            }
            transaction.commit()?;
            Ok(selection)
        })
    }

    /// Requests a route change with last-selection-wins semantics. A busy admitted turn stores
    /// the target as pending; an idle seat stores it as current for its next admission.
    ///
    /// # Errors
    /// Returns an error when the expected revision is stale, the
    /// target is invalid, or the Store cannot persist the selection.
    pub fn request_seat_model_change(
        &self,
        _command_id: CommandId,
        project: impl Into<Option<ProjectId>>,
        seat: SeatId,
        expected_revision: u64,
        target: SeatModelTarget,
    ) -> Result<SeatModelSelection, StoreError> {
        let project = project.into();
        validate_target(&target)?;
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            validate_seat(&transaction, project, seat)?;
            let current = load_selection(&transaction, project, seat)?;
            if current.revision != expected_revision {
                return Err(StoreError::RevisionConflict);
            }
            let busy = seat_has_active_work(&transaction, project, seat)?;
            let same_as_current = current.current == target;
            let (next_current, next_pending, outcome) = if same_as_current {
                (
                    current.current.clone(),
                    None,
                    if current.pending.is_some() {
                        SeatModelSelectionOutcome::Cleared
                    } else {
                        SeatModelSelectionOutcome::Applied
                    },
                )
            } else if busy {
                (
                    current.current.clone(),
                    Some(target),
                    if current.pending.is_some() {
                        SeatModelSelectionOutcome::Superseded
                    } else {
                        SeatModelSelectionOutcome::Pending
                    },
                )
            } else {
                (target, None, SeatModelSelectionOutcome::Applied)
            };
            let revision = current
                .revision
                .checked_add(1)
                .ok_or(StoreError::MalformedRecord)?;
            persist_selection(
                &transaction,
                project,
                seat,
                revision,
                &next_current,
                next_pending.as_ref(),
                outcome,
            )?;
            let selection = SeatModelSelection {
                project,
                seat,
                revision,
                current: next_current,
                pending: next_pending,
                outcome: Some(outcome),
            };
            transaction.commit()?;
            Ok(selection)
        })
    }

    /// Marks the matching pending model route failed without replacing the current route.
    ///
    /// The Runtime calls this after it observes that a pending target is unavailable. Revision
    /// and target are checked again inside the write transaction so a newer selection always
    /// wins. `Ok(None)` means the observation became stale or the seat is still active.
    ///
    /// # Errors
    ///
    /// Returns an error if the target is invalid or the database transaction fails.
    pub fn fail_pending_seat_model_change(
        &self,
        _command_id: CommandId,
        project: impl Into<Option<ProjectId>>,
        seat: SeatId,
        expected_revision: u64,
        target: &SeatModelTarget,
    ) -> Result<Option<SeatModelSelection>, StoreError> {
        let project = project.into();
        validate_target(target)?;
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            validate_seat(&transaction, project, seat)?;
            let current = load_selection(&transaction, project, seat)?;
            if current.revision != expected_revision
                || current.pending.as_ref() != Some(target)
                || current.outcome == Some(SeatModelSelectionOutcome::Failed)
                || seat_has_active_work(&transaction, project, seat)?
            {
                transaction.commit()?;
                return Ok(None);
            }
            let revision = current
                .revision
                .checked_add(1)
                .ok_or(StoreError::MalformedRecord)?;
            persist_selection(
                &transaction,
                project,
                seat,
                revision,
                &current.current,
                Some(target),
                SeatModelSelectionOutcome::Failed,
            )?;
            let failed = SeatModelSelection {
                project,
                seat,
                revision,
                current: current.current,
                pending: Some(target.clone()),
                outcome: Some(SeatModelSelectionOutcome::Failed),
            };
            transaction.commit()?;
            Ok(Some(failed))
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
        return Err(StoreError::SeatNotFound);
    };
    let current: SeatModelTarget = current
        .map(|json| serde_json::from_str(&json))
        .transpose()?
        .unwrap_or(SeatModelTarget::HostDefault);
    let pending: Option<SeatModelTarget> = pending
        .map(|json| serde_json::from_str(&json))
        .transpose()?;
    validate_target(&current)?;
    if let Some(target) = pending.as_ref() {
        validate_target(target)?;
    }
    Ok(SeatModelSelection {
        project,
        seat,
        revision: u64::try_from(revision)
            .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
        current,
        pending,
        outcome: outcome
            .map(|text| serde_json::from_value(serde_json::Value::String(text)))
            .transpose()?,
    })
}

pub(super) fn validate_admission(
    transaction: &Transaction<'_>,
    project: Option<ProjectId>,
    seat: SeatId,
    admission: &SeatModelAdmission,
) -> Result<(), StoreError> {
    validate_route(&admission.route)?;
    let selection = load_selection(transaction, project, seat)?;
    if selection.revision != admission.expected_revision {
        return Err(StoreError::RevisionConflict);
    }
    if !admission.apply_pending {
        return Ok(());
    }
    if selection.outcome == Some(SeatModelSelectionOutcome::Failed) && selection.pending.is_some() {
        return Err(StoreError::RevisionConflict);
    }
    let selected = selection.pending.as_ref().unwrap_or(&selection.current);
    if selected != &admission.target {
        return Err(StoreError::RevisionConflict);
    }
    if let SeatModelTarget::Explicit(route) = selected
        && route != &admission.route
    {
        return Err(StoreError::RevisionConflict);
    }
    Ok(())
}

fn validate_route(route: &SeatModelRoute) -> Result<(), StoreError> {
    SeatModelRoute::new(route.route_id.clone())
        .map(|_| ())
        .map_err(|_| StoreError::InvalidSeatModelRoute)
}

fn validate_target(target: &SeatModelTarget) -> Result<(), StoreError> {
    if let SeatModelTarget::Explicit(route) = target {
        validate_route(route)?;
    }
    Ok(())
}

pub(super) fn apply_pending_for_admission(
    transaction: &Transaction<'_>,
    project: Option<ProjectId>,
    seat: SeatId,
    admission: &SeatModelAdmission,
    _command_id: CommandId,
) -> Result<(), StoreError> {
    if !admission.apply_pending {
        return Ok(());
    }
    let selection = load_selection(transaction, project, seat)?;
    let Some(pending) = selection.pending else {
        return Ok(());
    };
    if selection.outcome == Some(SeatModelSelectionOutcome::Failed) {
        return Err(StoreError::RevisionConflict);
    }
    if pending != admission.target {
        return Err(StoreError::RevisionConflict);
    }
    if let SeatModelTarget::Explicit(route) = &pending
        && route != &admission.route
    {
        return Err(StoreError::RevisionConflict);
    }
    let revision = selection
        .revision
        .checked_add(1)
        .ok_or(StoreError::MalformedRecord)?;
    persist_selection(
        transaction,
        project,
        seat,
        revision,
        &pending,
        None,
        SeatModelSelectionOutcome::Applied,
    )?;
    Ok(())
}

fn seat_has_active_work(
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

fn validate_seat(
    transaction: &Transaction<'_>,
    project: Option<ProjectId>,
    seat: SeatId,
) -> Result<(), StoreError> {
    let exists: bool = transaction.query_row(
        "SELECT EXISTS(SELECT 1 FROM seats WHERE project_id IS ?1 AND id=?2)",
        params![project.map(|id| id.to_string()), seat.to_string()],
        |row| row.get(0),
    )?;
    if exists {
        Ok(())
    } else {
        Err(StoreError::SeatNotFound)
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "The selection fields are committed together within the caller's transaction."
)]
fn persist_selection(
    transaction: &Transaction<'_>,
    project: Option<ProjectId>,
    seat: SeatId,
    revision: u64,
    current: &SeatModelTarget,
    pending: Option<&SeatModelTarget>,
    outcome: SeatModelSelectionOutcome,
) -> Result<(), StoreError> {
    let current_json = Some(serde_json::to_string(current)?);
    let pending_json = pending.map(serde_json::to_string).transpose()?;
    let outcome_text = serde_json::to_value(outcome)?
        .as_str()
        .ok_or(StoreError::MalformedRecord)?
        .to_owned();
    let changed = transaction.execute(
        "UPDATE seats SET model_route_current_json=?3,model_route_pending_json=?4,
         model_route_revision=?5,model_route_outcome=?6 WHERE project_id IS ?1 AND id=?2",
        params![
            project.map(|id| id.to_string()),
            seat.to_string(),
            current_json,
            pending_json,
            i64::try_from(revision)
                .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
            outcome_text,
        ],
    )?;
    if changed != 1 {
        return Err(StoreError::SeatNotFound);
    }
    Ok(())
}

#[cfg(test)]
mod tests;
