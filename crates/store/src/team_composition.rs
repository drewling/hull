use super::{
    Actor, AggregateId, CommandId, CommitReceipt, DomainEvent, ProjectId, RunId, Scope, SeatId,
    Store, StoreError, Timestamp, append_event, next_aggregate_version, project_lead,
    project_receipt, timestamp_text, validate_run_owner, validate_seat_membership,
};
use hull_core::PodId;
use rusqlite::{OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct CreatePodInput {
    pub command_id: CommandId,
    pub project: ProjectId,
    pub pod: PodId,
    pub name: String,
    pub actor: Actor,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct RenamePodInput {
    pub command_id: CommandId,
    pub project: ProjectId,
    pub pod: PodId,
    pub name: String,
    pub actor: Actor,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct RenameSeatInput {
    pub command_id: CommandId,
    pub project: ProjectId,
    pub seat: SeatId,
    pub name: String,
    pub purpose: Option<String>,
    pub actor: Actor,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SetSeatPodInput {
    pub command_id: CommandId,
    pub project: ProjectId,
    pub seat: SeatId,
    pub pod: Option<PodId>,
    pub actor: Actor,
}

impl Store {
    /// Updates a project seat's name and optional replacement purpose atomically. `None` leaves
    /// the current purpose unchanged.
    ///
    /// # Errors
    /// Returns an error when the seat is outside the project, the name or purpose is invalid, or
    /// persistence fails.
    pub fn rename_seat(&self, input: RenameSeatInput) -> Result<CommitReceipt, StoreError> {
        self.rename_seat_inner(input, None)
    }

    /// Updates a seat's name and optional replacement purpose only while the verified run owner is
    /// the active project lead. `None` leaves the current purpose unchanged.
    ///
    /// # Errors
    /// Returns an error if the run is not owned by the active project lead, the requested seat is
    /// outside the project, the name or purpose is invalid, or persistence fails.
    pub fn rename_seat_for_lead(
        &self,
        input: RenameSeatInput,
        run: RunId,
        seat: SeatId,
    ) -> Result<CommitReceipt, StoreError> {
        self.rename_seat_inner(input, Some((run, seat)))
    }

    fn rename_seat_inner(
        &self,
        input: RenameSeatInput,
        lead_run: Option<(RunId, SeatId)>,
    ) -> Result<CommitReceipt, StoreError> {
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            validate_lead_mutation(&transaction, input.project, input.actor, lead_run)?;
            if let Actor::Seat(actor_seat) = input.actor {
                validate_seat_membership(&transaction, input.project, actor_seat)?;
            }
            if !valid_team_name(&input.name) {
                return Err(StoreError::InvalidSeatName);
            }
            if input.purpose.as_deref().is_some_and(|text| {
                text.trim().is_empty()
                    || text.len() > super::MAX_SEAT_PURPOSE_BYTES
                    || text.contains('\0')
            }) {
                return Err(StoreError::InvalidSeatPurpose);
            }
            let project_id = input.project.to_string();
            let seat_id = input.seat.to_string();
            let current_name: Option<String> = transaction
                .query_row(
                    "SELECT name FROM seats WHERE id=?1 AND project_id=?2",
                    params![seat_id, project_id],
                    |row| row.get(0),
                )
                .optional()?;
            let Some(current_name) = current_name else {
                return Err(StoreError::SeatNotFound);
            };
            let current_purpose: Option<String> = if input.purpose.is_some() {
                transaction
                    .query_row(
                        "SELECT json_extract(payload,'$.event.data.purpose') FROM events
                         WHERE project_id=?1 AND json_extract(payload,'$.event.data.seat')=?2
                         AND json_extract(payload,'$.event.kind') IN ('seat_created','seat_updated')
                         AND json_extract(payload,'$.event.data.purpose') IS NOT NULL
                         ORDER BY cursor DESC LIMIT 1",
                        params![project_id, seat_id],
                        |row| row.get(0),
                    )
                    .optional()?
            } else {
                None
            };
            let name_changed = current_name != input.name;
            let purpose_changed = input
                .purpose
                .as_deref()
                .is_some_and(|purpose| current_purpose.as_deref() != Some(purpose));
            if !name_changed && !purpose_changed {
                let receipt = project_receipt(input.command_id, None);
                transaction.commit()?;
                return Ok(receipt);
            }
            if name_changed {
                transaction.execute(
                    "UPDATE seats SET name=?1 WHERE id=?2 AND project_id=?3",
                    params![input.name, seat_id, project_id],
                )?;
            }
            let scope = Scope::new(input.project, None, None)
                .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?;
            let event = match input.purpose {
                Some(purpose) if purpose_changed => DomainEvent::SeatUpdated {
                    seat: input.seat,
                    name: input.name,
                    purpose,
                },
                _ => DomainEvent::SeatRenamed {
                    seat: input.seat,
                    name: input.name,
                },
            };
            let cursor = append_event(
                &transaction,
                &scope,
                AggregateId::Seat(input.seat),
                next_aggregate_version(&transaction, "seat", &input.seat.to_string())?,
                input.command_id,
                input.actor,
                event,
            )?;
            let receipt = project_receipt(input.command_id, Some(cursor));
            transaction.commit()?;
            Ok(receipt)
        })
    }

    /// Creates a named pod in one project and records its event atomically.
    ///
    /// # Errors
    ///
    /// Returns an error for an invalid or duplicate pod name/ID, a missing project, conflicting
    /// command, or persistence failure.
    pub fn create_pod(&self, input: CreatePodInput) -> Result<CommitReceipt, StoreError> {
        self.create_pod_inner(input, None)
    }

    /// Creates a pod only if the verified run owner is still the active project lead.
    ///
    /// # Errors
    /// Returns an error if the run is not owned by the active project lead, the project lead
    /// changed, or the command fails.
    pub fn create_pod_for_lead(
        &self,
        input: CreatePodInput,
        run: RunId,
        seat: SeatId,
    ) -> Result<CommitReceipt, StoreError> {
        self.create_pod_inner(input, Some((run, seat)))
    }

    fn create_pod_inner(
        &self,
        input: CreatePodInput,
        lead_run: Option<(RunId, SeatId)>,
    ) -> Result<CommitReceipt, StoreError> {
        let created_at = Timestamp::now();
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            validate_lead_mutation(&transaction, input.project, input.actor, lead_run)?;
            if let Actor::Seat(actor_seat) = input.actor {
                validate_seat_membership(&transaction, input.project, actor_seat)?;
            }
            if !valid_team_name(&input.name) {
                return Err(StoreError::InvalidPodName);
            }
            let project_exists: bool = transaction.query_row(
                "SELECT EXISTS(SELECT 1 FROM projects WHERE id=?1)",
                [input.project.to_string()],
                |row| row.get(0),
            )?;
            if !project_exists {
                return Err(StoreError::ProjectNotFound);
            }
            let pod_exists: bool = transaction.query_row(
                "SELECT EXISTS(SELECT 1 FROM pods WHERE id=?1)",
                [input.pod.to_string()],
                |row| row.get(0),
            )?;
            if pod_exists {
                return Err(StoreError::PodAlreadyExists);
            }
            let same_name: bool = transaction.query_row(
                "SELECT EXISTS(SELECT 1 FROM pods WHERE project_id=?1 AND name=?2)",
                params![input.project.to_string(), input.name],
                |row| row.get(0),
            )?;
            if same_name {
                return Err(StoreError::PodNameAlreadyExists);
            }
            transaction.execute(
                "INSERT INTO pods(id,project_id,name,created_at) VALUES (?1,?2,?3,?4)",
                params![
                    input.pod.to_string(),
                    input.project.to_string(),
                    input.name,
                    timestamp_text(created_at),
                ],
            )?;
            let scope = Scope::new(input.project, None, None)
                .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?;
            let cursor = append_event(
                &transaction,
                &scope,
                AggregateId::Pod(input.pod),
                next_aggregate_version(&transaction, "pod", &input.pod.to_string())?,
                input.command_id,
                input.actor,
                DomainEvent::PodCreated {
                    pod: input.pod,
                    name: input.name,
                },
            )?;
            let receipt = project_receipt(input.command_id, Some(cursor));
            transaction.commit()?;
            Ok(receipt)
        })
    }

    /// Renames a project-local pod and records its event atomically.
    ///
    /// # Errors
    ///
    /// Returns an error when the pod is outside the project, the name is invalid or already used
    /// in the project, or persistence fails.
    pub fn rename_pod(&self, input: RenamePodInput) -> Result<CommitReceipt, StoreError> {
        self.rename_pod_inner(input, None)
    }

    /// Renames a pod only if the verified run owner is still the active project lead.
    ///
    /// # Errors
    /// Returns an error if the run is not owned by the active project lead, the project lead
    /// changed, or the command fails.
    pub fn rename_pod_for_lead(
        &self,
        input: RenamePodInput,
        run: RunId,
        seat: SeatId,
    ) -> Result<CommitReceipt, StoreError> {
        self.rename_pod_inner(input, Some((run, seat)))
    }

    fn rename_pod_inner(
        &self,
        input: RenamePodInput,
        lead_run: Option<(RunId, SeatId)>,
    ) -> Result<CommitReceipt, StoreError> {
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            validate_lead_mutation(&transaction, input.project, input.actor, lead_run)?;
            if let Actor::Seat(actor_seat) = input.actor {
                validate_seat_membership(&transaction, input.project, actor_seat)?;
            }
            if !valid_team_name(&input.name) {
                return Err(StoreError::InvalidPodName);
            }
            let project_id = input.project.to_string();
            let pod_id = input.pod.to_string();
            let current_name: Option<String> = transaction
                .query_row(
                    "SELECT name FROM pods WHERE id=?1 AND project_id=?2",
                    params![pod_id, project_id],
                    |row| row.get(0),
                )
                .optional()?;
            let Some(current_name) = current_name else {
                return Err(StoreError::PodNotFound);
            };
            if current_name == input.name {
                let receipt = project_receipt(input.command_id, None);
                transaction.commit()?;
                return Ok(receipt);
            }
            let same_name: bool = transaction.query_row(
                "SELECT EXISTS(SELECT 1 FROM pods WHERE project_id=?1 AND name=?2 AND id<>?3)",
                params![project_id, input.name, pod_id],
                |row| row.get(0),
            )?;
            if same_name {
                return Err(StoreError::PodNameAlreadyExists);
            }
            transaction.execute(
                "UPDATE pods SET name=?1 WHERE id=?2 AND project_id=?3",
                params![input.name, pod_id, project_id],
            )?;
            let scope = Scope::new(input.project, None, None)
                .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?;
            let cursor = append_event(
                &transaction,
                &scope,
                AggregateId::Pod(input.pod),
                next_aggregate_version(&transaction, "pod", &input.pod.to_string())?,
                input.command_id,
                input.actor,
                DomainEvent::PodRenamed {
                    pod: input.pod,
                    name: input.name,
                },
            )?;
            let receipt = project_receipt(input.command_id, Some(cursor));
            transaction.commit()?;
            Ok(receipt)
        })
    }

    /// Assigns or moves a seat to a project-local pod; None places it in Ungrouped.
    ///
    /// # Errors
    ///
    /// Returns an error when the seat or pod is outside the project, or persistence fails.
    pub fn set_seat_pod(&self, input: SetSeatPodInput) -> Result<CommitReceipt, StoreError> {
        self.set_seat_pod_inner(input, None)
    }

    /// Assigns a seat only if the verified run owner is still the active project lead.
    ///
    /// # Errors
    /// Returns an error if the run is not owned by the active project lead, the project lead
    /// changed, or the command fails.
    pub fn set_seat_pod_for_lead(
        &self,
        input: SetSeatPodInput,
        run: RunId,
        seat: SeatId,
    ) -> Result<CommitReceipt, StoreError> {
        self.set_seat_pod_inner(input, Some((run, seat)))
    }

    fn set_seat_pod_inner(
        &self,
        input: SetSeatPodInput,
        lead_run: Option<(RunId, SeatId)>,
    ) -> Result<CommitReceipt, StoreError> {
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            validate_lead_mutation(&transaction, input.project, input.actor, lead_run)?;
            if let Actor::Seat(actor_seat) = input.actor {
                validate_seat_membership(&transaction, input.project, actor_seat)?;
            }
            let project_id = input.project.to_string();
            let seat_project: Option<String> = transaction
                .query_row(
                    "SELECT project_id FROM seats WHERE id=?1",
                    [input.seat.to_string()],
                    |row| row.get(0),
                )
                .optional()?;
            if seat_project.as_deref() != Some(project_id.as_str()) {
                return Err(StoreError::SeatNotFound);
            }
            if let Some(pod) = input.pod {
                let pod_project: Option<String> = transaction
                    .query_row(
                        "SELECT project_id FROM pods WHERE id=?1",
                        [pod.to_string()],
                        |row| row.get(0),
                    )
                    .optional()?;
                if pod_project.as_deref() != Some(project_id.as_str()) {
                    return Err(StoreError::PodNotFound);
                }
            }
            let current_pod: Option<String> = transaction.query_row(
                "SELECT pod_id FROM seats WHERE id=?1 AND project_id=?2",
                params![input.seat.to_string(), input.project.to_string()],
                |row| row.get(0),
            )?;
            let new_pod = input.pod.map(|pod| pod.to_string());
            if current_pod == new_pod {
                let receipt = project_receipt(input.command_id, None);
                transaction.commit()?;
                return Ok(receipt);
            }
            transaction.execute(
                "UPDATE seats SET pod_id=?1 WHERE id=?2 AND project_id=?3",
                params![new_pod, input.seat.to_string(), input.project.to_string()],
            )?;
            let scope = Scope::new(input.project, None, None)
                .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?;
            let cursor = append_event(
                &transaction,
                &scope,
                AggregateId::Seat(input.seat),
                next_aggregate_version(&transaction, "seat", &input.seat.to_string())?,
                input.command_id,
                input.actor,
                DomainEvent::SeatPodChanged {
                    seat: input.seat,
                    pod: input.pod,
                },
            )?;
            let receipt = project_receipt(input.command_id, Some(cursor));
            transaction.commit()?;
            Ok(receipt)
        })
    }
}

pub(super) fn validate_lead_mutation(
    transaction: &rusqlite::Transaction<'_>,
    project: ProjectId,
    actor: Actor,
    lead_run: Option<(RunId, SeatId)>,
) -> Result<(), StoreError> {
    let Some((run, seat)) = lead_run else {
        return Ok(());
    };
    if actor != Actor::Seat(seat) {
        return Err(StoreError::ProjectLeadUnavailable);
    }
    validate_run_owner(transaction, run, project, seat).map_err(|error| match error {
        StoreError::ProjectNotFound => StoreError::ProjectLeadUnavailable,
        error => error,
    })?;
    if !project_lead::lead_matches(transaction, project, seat)? {
        return Err(StoreError::ProjectLeadUnavailable);
    }
    Ok(())
}

fn valid_team_name(name: &str) -> bool {
    !name.trim().is_empty() && name.chars().count() <= 128 && !name.chars().any(char::is_control)
}

#[cfg(test)]
mod tests;
