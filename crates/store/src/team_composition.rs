use super::{
    Actor, ProjectId, RunId, SeatId, Store, StoreError, Timestamp, timestamp_text,
    validate_seat_membership,
};
use hull_core::{CreatePodInput, RenamePodInput, RenameSeatInput, SetSeatPodInput};
use rusqlite::{OptionalExtension, TransactionBehavior, params};

impl Store {
    /// Renames a project seat atomically.
    ///
    /// # Errors
    /// Returns an error when the seat is outside the project, the name is invalid, or persistence
    /// fails.
    pub fn rename_seat(&self, input: RenameSeatInput) -> Result<(), StoreError> {
        self.rename_seat_inner(input, None)
    }

    /// Renames a seat for a verified project run owner.
    ///
    /// # Errors
    /// Returns an error if the run owner is invalid, the requested seat is
    /// outside the project, the name is invalid, or persistence fails.
    pub fn rename_seat_for_run_owner(
        &self,
        input: RenameSeatInput,
        run: RunId,
        seat: SeatId,
    ) -> Result<(), StoreError> {
        self.rename_seat_inner(input, Some((run, seat)))
    }

    fn rename_seat_inner(
        &self,
        input: RenameSeatInput,
        run_owner: Option<(RunId, SeatId)>,
    ) -> Result<(), StoreError> {
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            validate_seat_mutation(&transaction, input.project, input.actor, run_owner)?;
            if run_owner.is_none()
                && let Actor::Seat(actor_seat) = input.actor
            {
                validate_seat_membership(&transaction, input.project, actor_seat)?;
            }
            if input.name.trim().is_empty() || input.name.chars().any(char::is_control) {
                return Err(StoreError::InvalidSeatName);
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
            if current_name == input.name {
                transaction.commit()?;
                return Ok(());
            }
            let name = input.name;
            transaction.execute(
                "UPDATE seats SET name=?1 WHERE id=?2 AND project_id=?3",
                params![name, seat_id, project_id],
            )?;
            transaction.commit()?;
            Ok(())
        })
    }

    /// Creates a named pod in one project atomically.
    ///
    /// # Errors
    ///
    /// Returns an error for an invalid or duplicate pod name/ID, a missing project, or
    /// persistence failure.
    pub fn create_pod(&self, input: CreatePodInput) -> Result<(), StoreError> {
        self.create_pod_inner(input, None)
    }

    /// Creates a pod for a verified project run owner.
    ///
    /// # Errors
    /// Returns an error if run ownership or project membership is invalid, or the command fails.
    pub fn create_pod_for_run_owner(
        &self,
        input: CreatePodInput,
        run: RunId,
        seat: SeatId,
    ) -> Result<(), StoreError> {
        self.create_pod_inner(input, Some((run, seat)))
    }

    fn create_pod_inner(
        &self,
        input: CreatePodInput,
        run_owner: Option<(RunId, SeatId)>,
    ) -> Result<(), StoreError> {
        let created_at = Timestamp::now();
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            validate_seat_mutation(&transaction, input.project, input.actor, run_owner)?;
            if run_owner.is_none()
                && let Actor::Seat(actor_seat) = input.actor
            {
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
                return Err(StoreError::Conflict("pod ID already exists"));
            }
            let same_name: bool = transaction.query_row(
                "SELECT EXISTS(SELECT 1 FROM pods WHERE project_id=?1 AND name=?2)",
                params![input.project.to_string(), input.name],
                |row| row.get(0),
            )?;
            if same_name {
                return Err(StoreError::PodNameAlreadyExists);
            }
            let name = input.name;
            transaction.execute(
                "INSERT INTO pods(id,project_id,name,created_at) VALUES (?1,?2,?3,?4)",
                params![
                    input.pod.to_string(),
                    input.project.to_string(),
                    name,
                    timestamp_text(created_at),
                ],
            )?;
            transaction.commit()?;
            Ok(())
        })
    }

    /// Renames a project-local pod atomically.
    ///
    /// # Errors
    ///
    /// Returns an error when the pod is outside the project, the name is invalid or already used
    /// in the project, or persistence fails.
    pub fn rename_pod(&self, input: RenamePodInput) -> Result<(), StoreError> {
        self.rename_pod_inner(input, None)
    }

    /// Renames a pod for a verified project run owner.
    ///
    /// # Errors
    /// Returns an error if run ownership or project membership is invalid, or the command fails.
    pub fn rename_pod_for_run_owner(
        &self,
        input: RenamePodInput,
        run: RunId,
        seat: SeatId,
    ) -> Result<(), StoreError> {
        self.rename_pod_inner(input, Some((run, seat)))
    }

    fn rename_pod_inner(
        &self,
        input: RenamePodInput,
        run_owner: Option<(RunId, SeatId)>,
    ) -> Result<(), StoreError> {
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            validate_seat_mutation(&transaction, input.project, input.actor, run_owner)?;
            if run_owner.is_none()
                && let Actor::Seat(actor_seat) = input.actor
            {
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
                transaction.commit()?;
                return Ok(());
            }
            let same_name: bool = transaction.query_row(
                "SELECT EXISTS(SELECT 1 FROM pods WHERE project_id=?1 AND name=?2 AND id<>?3)",
                params![project_id, input.name, pod_id],
                |row| row.get(0),
            )?;
            if same_name {
                return Err(StoreError::PodNameAlreadyExists);
            }
            let name = input.name;
            transaction.execute(
                "UPDATE pods SET name=?1 WHERE id=?2 AND project_id=?3",
                params![name, pod_id, project_id],
            )?;
            transaction.commit()?;
            Ok(())
        })
    }

    /// Assigns or moves a seat to a project-local pod; None places it in Ungrouped.
    ///
    /// # Errors
    ///
    /// Returns an error when the seat or pod is outside the project, or persistence fails.
    pub fn set_seat_pod(&self, input: SetSeatPodInput) -> Result<(), StoreError> {
        self.set_seat_pod_inner(input, None)
    }

    /// Assigns a seat for a verified project run owner.
    ///
    /// # Errors
    /// Returns an error if run ownership or project membership is invalid, or the command fails.
    pub fn set_seat_pod_for_run_owner(
        &self,
        input: SetSeatPodInput,
        run: RunId,
        seat: SeatId,
    ) -> Result<(), StoreError> {
        self.set_seat_pod_inner(input, Some((run, seat)))
    }

    fn set_seat_pod_inner(
        &self,
        input: SetSeatPodInput,
        run_owner: Option<(RunId, SeatId)>,
    ) -> Result<(), StoreError> {
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            validate_seat_mutation(&transaction, input.project, input.actor, run_owner)?;
            if run_owner.is_none()
                && let Actor::Seat(actor_seat) = input.actor
            {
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
                transaction.commit()?;
                return Ok(());
            }
            transaction.execute(
                "UPDATE seats SET pod_id=?1 WHERE id=?2 AND project_id=?3",
                params![new_pod, input.seat.to_string(), input.project.to_string()],
            )?;
            transaction.commit()?;
            Ok(())
        })
    }
}

pub(super) fn validate_seat_mutation(
    transaction: &rusqlite::Transaction<'_>,
    project: ProjectId,
    actor: Actor,
    run_owner: Option<(RunId, SeatId)>,
) -> Result<(), StoreError> {
    let Some((run, seat)) = run_owner else {
        return Ok(());
    };
    if actor != Actor::Seat(seat) {
        return Err(StoreError::WrongOwner);
    }
    super::runs::validate_live_run_owner(transaction, run, seat)?;
    super::seat_view::ensure_project_active(transaction, project)
}

fn valid_team_name(name: &str) -> bool {
    !name.trim().is_empty() && name.chars().count() <= 128 && !name.chars().any(char::is_control)
}

#[cfg(test)]
mod tests;
