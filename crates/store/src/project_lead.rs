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

    /// Provisions a new dedicated lead seat only for an uninitialized project.
    ///
    /// A revoked project remains revoked. Call `restore_project_lead` only from a trusted host
    /// recovery path. The seat and project event commit atomically.
    ///
    /// # Errors
    /// Returns an error if the project is missing, revoked, malformed, or persistence fails.
    pub fn ensure_project_lead(
        &self,
        project: ProjectId,
        new_seat: SeatId,
        initial_model: Option<&hull_core::SeatModelRoute>,
    ) -> Result<ProjectLeadProvision, StoreError> {
        provision_lead(
            self,
            project,
            new_seat,
            ProvisionAuthority::Ensure,
            initial_model,
        )
    }

    /// Ensures a lead for an active project on behalf of a currently admitted run owner.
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
        provision_lead(
            self,
            project,
            new_seat,
            ProvisionAuthority::Run(caller),
            initial_model,
        )
    }

    /// Restores a revoked project with a newly created dedicated lead seat.
    ///
    /// The revoked seat is never reused or promoted. Repeated calls after a successful restore
    /// return the active designation without creating another seat.
    ///
    /// # Errors
    /// Returns an error if the project is missing, uninitialized, malformed, or persistence fails.
    pub fn restore_project_lead(
        &self,
        project: ProjectId,
        new_seat: SeatId,
        initial_model: Option<&hull_core::SeatModelRoute>,
    ) -> Result<ProjectLeadProvision, StoreError> {
        provision_lead(
            self,
            project,
            new_seat,
            ProvisionAuthority::Restore,
            initial_model,
        )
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
                return Err(StoreError::ProjectLeadChanged);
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

    /// Revokes a project lead through a trusted host lifecycle path.
    ///
    /// The seat and its work remain intact. Revocation is sticky and clears the active designation.
    ///
    /// # Errors
    /// Returns an error if the expected lead is stale or the project is not designated.
    pub fn revoke_project_lead(
        &self,
        project: ProjectId,
        expected_current: SeatId,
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
                return Err(StoreError::ProjectLeadChanged);
            }
            transaction.execute(
                "UPDATE projects SET lead_state='revoked',lead_seat_id=NULL WHERE id=?1 AND lead_state='designated' AND lead_seat_id=?2",
                params![project.to_string(), current_lead.to_string()],
            )?;
            transaction.commit()?;
            Ok(())
        })
    }
}

#[derive(Clone, Copy)]
enum ProvisionAuthority {
    Ensure,
    Restore,
    Run((RunId, SeatId)),
}

fn provision_lead(
    store: &Store,
    project: ProjectId,
    new_seat: SeatId,
    authority: ProvisionAuthority,
    initial_model: Option<&hull_core::SeatModelRoute>,
) -> Result<ProjectLeadProvision, StoreError> {
    store.with_connection(|connection| {
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let ProvisionAuthority::Run((run, owner)) = authority {
            crate::runs::validate_live_message_sender(&transaction, run, owner)?;
            crate::work_validation::validate_active_project(&transaction, project)?;
        }
        let current = read_designation(&transaction, project)?;
        match current.state {
            ProjectLeadState::Designated => {
                return Ok(ProjectLeadProvision {
                    designation: current,
                    created: false,
                });
            }
            ProjectLeadState::Revoked if !matches!(authority, ProvisionAuthority::Restore) => {
                return Err(StoreError::ProjectLeadUnavailable);
            }
            ProjectLeadState::Uninitialized if matches!(authority, ProvisionAuthority::Restore) => {
                return Err(StoreError::ProjectLeadNotRevoked);
            }
            ProjectLeadState::Uninitialized | ProjectLeadState::Revoked => {}
        }
        let seat_exists: bool = transaction.query_row(
            "SELECT EXISTS(SELECT 1 FROM seats WHERE id=?1)",
            [new_seat.to_string()],
            |row| row.get(0),
        )?;
        if seat_exists {
            return Err(StoreError::SeatAlreadyExists);
        }
        let model = initial_model.map(|route| {
            hull_core::SeatModelRoute::new(&route.route_id)
                .map(hull_core::SeatModelTarget::Explicit)
                .map_err(|_| StoreError::InvalidSeatModelRoute)
                .and_then(|target| serde_json::to_string(&target).map_err(StoreError::from))
        }).transpose()?;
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
    let state = match state.as_str() {
        "uninitialized" => ProjectLeadState::Uninitialized,
        "designated" => ProjectLeadState::Designated,
        "revoked" => ProjectLeadState::Revoked,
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
        (ProjectLeadState::Uninitialized | ProjectLeadState::Revoked, None) => None,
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

#[cfg(test)]
mod tests {
    use super::*;
    use hull_core::CommandId;

    #[test]
    fn project_lead_restore_creates_a_fresh_seat_after_sticky_revocation() {
        let directory = tempfile::tempdir().expect("temporary Store directory");
        let store = Store::open(directory.path().join("store.sqlite")).expect("open Store");
        let project = ProjectId::new();
        store
            .create_project(
                CommandId::new(),
                project,
                "Project",
                std::path::Path::new("/project"),
            )
            .expect("create project");
        let worker = SeatId::new();
        store
            .create_seat(CommandId::new(), project, worker, "Worker", "worker")
            .expect("create worker");

        let lead = SeatId::new();
        let initial = hull_core::SeatModelRoute::new("first-route").unwrap();
        let later_default = hull_core::SeatModelRoute::new("later-route").unwrap();
        let first = store
            .ensure_project_lead(project, lead, Some(&initial))
            .expect("provision lead");
        assert_eq!(first.designation.seat, Some(lead));
        let provisioned_roster = store.project_roster(project, 10).unwrap();
        let retry = store
            .ensure_project_lead(project, lead, Some(&later_default))
            .expect("return existing designation");
        assert_eq!(retry.designation.seat, Some(lead));
        assert_eq!(
            store.seat_model_selection(project, lead).unwrap().current,
            hull_core::SeatModelTarget::Explicit(initial)
        );
        assert_eq!(
            store.project_roster(project, 10).unwrap(),
            provisioned_roster
        );

        assert!(matches!(
            store.transfer_project_lead(project, lead, SeatId::new()),
            Err(StoreError::SeatNotFound)
        ));
        assert_eq!(
            store.project_roster(project, 10).unwrap(),
            provisioned_roster
        );
        store
            .transfer_project_lead(project, lead, worker)
            .expect("transfer lead designation");
        assert_eq!(
            store
                .project_lead_designation(project)
                .expect("transferred state")
                .seat,
            Some(worker)
        );
        assert!(matches!(
            store.transfer_project_lead(project, lead, worker),
            Err(StoreError::ProjectLeadChanged)
        ));

        assert!(matches!(
            store.revoke_project_lead(project, lead),
            Err(StoreError::ProjectLeadChanged)
        ));
        assert_eq!(
            store.project_lead_designation(project).unwrap().seat,
            Some(worker)
        );
        store
            .revoke_project_lead(project, worker)
            .expect("revoke lead");
        assert!(matches!(
            store.ensure_project_lead(project, SeatId::new(), None),
            Err(StoreError::ProjectLeadUnavailable)
        ));
        assert_eq!(
            store
                .project_lead_designation(project)
                .expect("revoked state"),
            ProjectLeadDesignation {
                state: ProjectLeadState::Revoked,
                seat: None,
            }
        );

        let restored = SeatId::new();
        store
            .restore_project_lead(project, restored, Some(&later_default))
            .expect("restore with fresh seat");
        assert_ne!(restored, lead);
        assert_eq!(
            store
                .seat_model_selection(project, restored)
                .unwrap()
                .current,
            hull_core::SeatModelTarget::Explicit(later_default)
        );
        assert_eq!(
            store
                .project_lead_designation(project)
                .expect("restored state")
                .seat,
            Some(restored)
        );
        let roster = store.project_roster(project, 10).expect("project roster");
        assert!(
            roster
                .seats
                .iter()
                .any(|seat| seat.id == worker && seat.role == "worker")
        );
        assert!(
            roster
                .seats
                .iter()
                .any(|seat| seat.id == lead && seat.role == OPERATOR_ROLE)
        );
        assert!(
            roster
                .seats
                .iter()
                .any(|seat| seat.id == restored && seat.role == OPERATOR_ROLE)
        );
    }
}
