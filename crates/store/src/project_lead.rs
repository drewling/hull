use super::{ProjectId, SeatId, Store, StoreError, Timestamp, timestamp_text};
use hull_core::{ProjectLeadDesignation, ProjectLeadState, RunId};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};

const LEAD_NAME: &str = "Lead";
const OPERATOR_ROLE: &str = "operator";

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ProjectLeadProvision {
    pub designation: ProjectLeadDesignation,
    /// True when a new seat and designation were created.
    pub created: bool,
}

impl Store {
    /// Reads the project lead designation without inferring authority from seat metadata.
    ///
    /// # Errors
    /// Returns an error if the project is missing or its persisted designation is malformed.
    pub fn project_lead_designation(
        &self,
        project: ProjectId,
    ) -> Result<ProjectLeadDesignation, StoreError> {
        self.with_connection(|connection| read_designation(connection, project))
    }

    /// Provisions a lead seat only when the project has no designated lead.
    ///
    /// # Errors
    /// Returns an error if the project is missing, malformed, or persistence fails.
    pub fn ensure_project_lead(
        &self,
        project: ProjectId,
        new_seat: SeatId,
        initial_model: Option<&hull_core::SeatModelRoute>,
    ) -> Result<ProjectLeadProvision, StoreError> {
        provision_lead(self, project, new_seat, None, initial_model)
    }

    /// Ensures a lead for a project on behalf of a currently admitted run owner.
    ///
    /// # Errors
    /// Returns an error if the run, sender, target project or designation is invalid.
    pub fn ensure_project_lead_for_run_owner(
        &self,
        project: ProjectId,
        new_seat: SeatId,
        initial_model: Option<&hull_core::SeatModelRoute>,
        caller: (RunId, SeatId),
    ) -> Result<ProjectLeadProvision, StoreError> {
        provision_lead(self, project, new_seat, Some(caller), initial_model)
    }

    /// Transfers a project lead designation through a trusted host lifecycle path.
    ///
    /// # Errors
    /// Returns an error if the expected lead is stale or the target is not a project member.
    pub fn transfer_project_lead(
        &self,
        project: ProjectId,
        expected_current: SeatId,
        next_lead: SeatId,
    ) -> Result<(), StoreError> {
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let current = read_designation(&transaction, project)?;
            let Some(current_lead) = current.seat.filter(|_| {
                current.state == ProjectLeadState::Designated
            }) else {
                return Err(StoreError::ProjectLeadUnavailable);
            };
            if current_lead != expected_current {
                return Err(StoreError::RevisionConflict);
            }
            validate_member(&transaction, project, next_lead)?;
            if current_lead == next_lead {
                transaction.commit()?;
                return Ok(());
            }
            transaction.execute(
                "UPDATE projects SET lead_seat_id=?2 WHERE id=?1 AND lead_state='designated' AND lead_seat_id=?3",
                params![project.to_string(), next_lead.to_string(), current_lead.to_string()],
            )?;
            transaction.commit()?;
            Ok(())
        })
    }
}

fn provision_lead(
    store: &Store,
    project: ProjectId,
    new_seat: SeatId,
    caller: Option<(RunId, SeatId)>,
    initial_model: Option<&hull_core::SeatModelRoute>,
) -> Result<ProjectLeadProvision, StoreError> {
    store.with_connection(|connection| {
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some((run, owner)) = caller {
            crate::runs::validate_live_message_sender(&transaction, run, owner)?;
            crate::work_validation::validate_active_project(&transaction, project)?;
        }
        let current = read_designation(&transaction, project)?;
        if current.state == ProjectLeadState::Designated {
            return Ok(ProjectLeadProvision {
                designation: current,
                created: false,
            });
        }
        let seat_exists: bool = transaction.query_row(
            "SELECT EXISTS(SELECT 1 FROM seats WHERE id=?1)",
            [new_seat.to_string()],
            |row| row.get(0),
        )?;
        if seat_exists {
            return Err(StoreError::Conflict("seat already exists"));
        }
        let model = initial_model
            .map(|route| {
                hull_core::SeatModelRoute::new(&route.route_id)
                    .map(hull_core::SeatModelTarget::Explicit)
                    .map_err(|_| StoreError::InvalidSeatModelRoute)
                    .and_then(|target| serde_json::to_string(&target).map_err(StoreError::from))
            })
            .transpose()?;
        transaction.execute(
            "INSERT INTO seats(id,project_id,name,role,created_at,model_route_current_json) VALUES (?1,?2,?3,?4,?5,?6)",
            params![
                new_seat.to_string(),
                project.to_string(),
                LEAD_NAME,
                OPERATOR_ROLE,
                timestamp_text(Timestamp::now()),
                model,
            ],
        )?;
        transaction.execute(
            "UPDATE projects SET lead_state='designated',lead_seat_id=?2 WHERE id=?1",
            params![project.to_string(), new_seat.to_string()],
        )?;
        transaction.commit()?;
        Ok(ProjectLeadProvision {
            designation: ProjectLeadDesignation {
                state: ProjectLeadState::Designated,
                seat: Some(new_seat),
            },
            created: true,
        })
    })
}

fn read_designation(
    connection: &Connection,
    project: ProjectId,
) -> Result<ProjectLeadDesignation, StoreError> {
    let row: Option<(String, Option<String>)> = connection
        .query_row(
            "SELECT lead_state,lead_seat_id FROM projects WHERE id=?1",
            [project.to_string()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    let Some((state, seat_text)) = row else {
        return Err(StoreError::ProjectNotFound);
    };
    // Older databases may still contain the removed revoked state. Treat it like an
    // uninitialized project so ordinary provisioning can continue without a migration.
    let state = match state.as_str() {
        "uninitialized" | "revoked" => ProjectLeadState::Uninitialized,
        "designated" => ProjectLeadState::Designated,
        _ => return Err(StoreError::InvalidProjectLeadDesignation),
    };
    let seat = match (state, seat_text) {
        (ProjectLeadState::Designated, Some(seat_text)) => {
            let seat = super::parse_id(&seat_text)
                .map_err(|_| StoreError::InvalidProjectLeadDesignation)?;
            validate_member(connection, project, seat)
                .map_err(|_| StoreError::InvalidProjectLeadDesignation)?;
            Some(seat)
        }
        (ProjectLeadState::Uninitialized, None) => None,
        _ => return Err(StoreError::InvalidProjectLeadDesignation),
    };
    Ok(ProjectLeadDesignation { state, seat })
}

fn validate_member(
    connection: &Connection,
    project: ProjectId,
    seat: SeatId,
) -> Result<(), StoreError> {
    let member_project: Option<String> = connection
        .query_row(
            "SELECT project_id FROM seats WHERE id=?1",
            [seat.to_string()],
            |row| row.get(0),
        )
        .optional()?;
    if member_project.as_deref() == Some(project.to_string().as_str()) {
        Ok(())
    } else {
        Err(StoreError::SeatNotFound)
    }
}
