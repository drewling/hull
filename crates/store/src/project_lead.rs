use super::{
    Actor, AggregateId, CommandId, CommitReceipt, DomainEvent, ProjectId, Scope, SeatId, Store,
    StoreError, Timestamp, append_event, lifecycle, next_aggregate_version, payload_hash,
    project_receipt, replay_receipt, save_receipt, timestamp_text,
};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};

const LEAD_NAME: &str = "Lead";
const LEAD_ROLE: &str = "lead";

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProjectLeadState {
    Uninitialized,
    Designated,
    Revoked,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ProjectLeadDesignation {
    pub state: ProjectLeadState,
    /// Present only while the designation is active.
    pub seat: Option<SeatId>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ProjectLeadProvision {
    pub designation: ProjectLeadDesignation,
    /// `None` means an existing designation was reused without a write.
    pub receipt: Option<CommitReceipt>,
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
    /// recovery path. The seat, project event, and receipt commit atomically.
    ///
    /// # Errors
    /// Returns an error if the project is missing, revoked, malformed, or persistence fails.
    pub fn ensure_project_lead(
        &self,
        command_id: CommandId,
        project: ProjectId,
        new_seat: SeatId,
    ) -> Result<ProjectLeadProvision, StoreError> {
        provision_lead(self, command_id, project, new_seat, false)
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
        command_id: CommandId,
        project: ProjectId,
        new_seat: SeatId,
    ) -> Result<ProjectLeadProvision, StoreError> {
        provision_lead(self, command_id, project, new_seat, true)
    }

    /// Transfers a project lead designation through a trusted host lifecycle path.
    ///
    /// # Errors
    /// Returns an error if the expected lead is stale or the target is not a project member.
    pub fn transfer_project_lead(
        &self,
        command_id: CommandId,
        project: ProjectId,
        expected_current: SeatId,
        next_lead: SeatId,
    ) -> Result<CommitReceipt, StoreError> {
        let hash = payload_hash(
            "transfer_project_lead.v1",
            &(project, expected_current, next_lead),
        )?;
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some(receipt) = replay_receipt(&transaction, command_id, &hash)? {
                return Ok(receipt);
            }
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
                let receipt = project_receipt(command_id, None);
                save_receipt(&transaction, &hash, &receipt)?;
                transaction.commit()?;
                return Ok(receipt);
            }
            transaction.execute(
                "UPDATE projects SET lead_seat_id=?2 WHERE id=?1 AND lead_state='designated' AND lead_seat_id=?3",
                params![project.to_string(), next_lead.to_string(), current_lead.to_string()],
            )?;
            let scope = project_scope(project)?;
            let cursor = append_event(
                &transaction,
                &scope,
                AggregateId::Project(project),
                next_aggregate_version(&transaction, "project", &project.to_string())?,
                command_id,
                Actor::User,
                DomainEvent::ProjectLeadTransferred {
                    from: current_lead,
                    to: next_lead,
                },
            )?;
            let receipt = project_receipt(command_id, Some(cursor));
            save_receipt(&transaction, &hash, &receipt)?;
            transaction.commit()?;
            Ok(receipt)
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
        command_id: CommandId,
        project: ProjectId,
        expected_current: SeatId,
    ) -> Result<CommitReceipt, StoreError> {
        let hash = payload_hash("revoke_project_lead.v1", &(project, expected_current))?;
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some(receipt) = replay_receipt(&transaction, command_id, &hash)? {
                return Ok(receipt);
            }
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
            let scope = project_scope(project)?;
            let cursor = append_event(
                &transaction,
                &scope,
                AggregateId::Project(project),
                next_aggregate_version(&transaction, "project", &project.to_string())?,
                command_id,
                Actor::User,
                DomainEvent::ProjectLeadRevoked { seat: current_lead },
            )?;
            let receipt = project_receipt(command_id, Some(cursor));
            save_receipt(&transaction, &hash, &receipt)?;
            transaction.commit()?;
            Ok(receipt)
        })
    }
}

fn provision_lead(
    store: &Store,
    command_id: CommandId,
    project: ProjectId,
    new_seat: SeatId,
    restore: bool,
) -> Result<ProjectLeadProvision, StoreError> {
    let operation = if restore {
        "restore_project_lead.v1"
    } else {
        "ensure_project_lead.v1"
    };
    let hash = payload_hash(operation, &(project, new_seat))?;
    let created_at = Timestamp::now();
    store.with_connection(|connection| {
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some(receipt) = replay_receipt(&transaction, command_id, &hash)? {
            return Ok(ProjectLeadProvision {
                designation: read_designation(&transaction, project)?,
                receipt: Some(receipt),
            });
        }
        let current = read_designation(&transaction, project)?;
        match current.state {
            ProjectLeadState::Designated => {
                return Ok(ProjectLeadProvision {
                    designation: current,
                    receipt: None,
                });
            }
            ProjectLeadState::Revoked if !restore => {
                return Err(StoreError::ProjectLeadUnavailable);
            }
            ProjectLeadState::Uninitialized if restore => {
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
        transaction.execute(
            "INSERT INTO seats(id,project_id,name,role,created_at) VALUES (?1,?2,?3,?4,?5)",
            params![
                new_seat.to_string(),
                project.to_string(),
                LEAD_NAME,
                LEAD_ROLE,
                timestamp_text(created_at),
            ],
        )?;
        lifecycle::initialize_seat_lifecycle(&transaction, project, new_seat, created_at)?;
        transaction.execute(
            "INSERT INTO seat_delivery_controls(project_id,seat_id,desired_policy,control_revision) VALUES(?1,?2,'automatic',0)",
            params![project.to_string(), new_seat.to_string()],
        )?;
        let scope = project_scope(project)?;
        let seat_cursor = append_event(
            &transaction,
            &scope,
            AggregateId::Seat(new_seat),
            1,
            command_id,
            Actor::System,
            DomainEvent::SeatCreated {
                seat: new_seat,
                name: LEAD_NAME.to_owned(),
                role: LEAD_ROLE.to_owned(),
            },
        )?;
        transaction.execute(
            "UPDATE projects SET lead_state='designated',lead_seat_id=?2 WHERE id=?1",
            params![project.to_string(), new_seat.to_string()],
        )?;
        let project_cursor = append_event(
            &transaction,
            &scope,
            AggregateId::Project(project),
            next_aggregate_version(&transaction, "project", &project.to_string())?,
            command_id,
            Actor::System,
            DomainEvent::ProjectLeadDesignated { seat: new_seat },
        )?;
        let receipt = CommitReceipt {
            command_id,
            first_cursor: Some(seat_cursor),
            last_cursor: Some(project_cursor),
            task: None,
            queue_item: None,
        };
        save_receipt(&transaction, &hash, &receipt)?;
        transaction.commit()?;
        Ok(ProjectLeadProvision {
            designation: ProjectLeadDesignation {
                state: ProjectLeadState::Designated,
                seat: Some(new_seat),
            },
            receipt: Some(receipt),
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

pub(super) fn lead_matches(
    connection: &Connection,
    project: ProjectId,
    seat: SeatId,
) -> Result<bool, StoreError> {
    let designation = read_designation(connection, project)?;
    Ok(designation.state == ProjectLeadState::Designated && designation.seat == Some(seat))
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

fn project_scope(project: ProjectId) -> Result<Scope, StoreError> {
    Scope::new(project, None, None)
        .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))
}

pub(super) fn migrate(connection: &mut Connection) -> Result<(), StoreError> {
    let version: i64 = connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
    if version < 29 {
        return Err(StoreError::MalformedRecord);
    }
    if version >= 30 {
        return Ok(());
    }
    if version != 29 {
        return Err(StoreError::MalformedRecord);
    }
    let existing_columns: i64 = connection.query_row(
        "SELECT COUNT(*) FROM pragma_table_info('projects') WHERE name IN ('lead_state','lead_seat_id')",
        [],
        |row| row.get(0),
    )?;
    if existing_columns == 1 {
        return Err(StoreError::MalformedRecord);
    }
    let transaction = connection.transaction_with_behavior(TransactionBehavior::Exclusive)?;
    if existing_columns == 0 {
        transaction.execute_batch(
            "ALTER TABLE projects ADD COLUMN lead_state TEXT NOT NULL DEFAULT 'uninitialized' CHECK(lead_state IN ('uninitialized','designated','revoked'));
             ALTER TABLE projects ADD COLUMN lead_seat_id TEXT REFERENCES seats(id)
                 CHECK((lead_state='designated' AND lead_seat_id IS NOT NULL) OR (lead_state IN ('uninitialized','revoked') AND lead_seat_id IS NULL));",
        )?;
    }
    transaction.execute_batch("PRAGMA user_version=30;")?;
    transaction.commit()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_lead_starts_awake(store: &Store, project: ProjectId, lead: SeatId) {
        let startup = store
            .startup_snapshot(project, 10)
            .expect("lead startup state");
        let seat = startup
            .seats
            .iter()
            .find(|seat| seat.seat == lead)
            .expect("lead is included in startup lifecycle snapshot");
        assert_eq!(seat.state, hull_core::SeatLifecycleState::Awake);
        assert_eq!(seat.revision, 1);
    }

    #[test]
    fn v29_projects_migrate_without_inferred_lead_authority() {
        let mut connection = Connection::open_in_memory().expect("open migration database");
        connection
            .execute_batch(
                "CREATE TABLE projects(id TEXT PRIMARY KEY);
                 CREATE TABLE seats(id TEXT PRIMARY KEY);
                 INSERT INTO projects(id) VALUES ('legacy-project');
                 PRAGMA user_version=29;",
            )
            .expect("prepare v29 database");

        migrate(&mut connection).expect("migrate lead designation");

        let designation: (String, Option<String>) = connection
            .query_row(
                "SELECT lead_state,lead_seat_id FROM projects WHERE id='legacy-project'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .expect("read migrated designation");
        assert_eq!(designation, ("uninitialized".to_owned(), None));
        assert_eq!(
            connection
                .pragma_query_value(None, "user_version", |row| row.get::<_, i64>(0))
                .expect("read schema version"),
            30
        );
    }

    #[test]
    fn project_lead_restore_creates_a_fresh_seat_after_sticky_revocation() {
        let directory = tempfile::tempdir().expect("temporary Store directory");
        let store = Store::open(directory.path().join("store.sqlite")).expect("open Store");
        let project = ProjectId::new();
        store
            .create_project(CommandId::new(), project, "Project")
            .expect("create project");
        let worker = SeatId::new();
        store
            .create_seat(CommandId::new(), project, worker, "Worker", "worker")
            .expect("create worker");

        assert_eq!(
            store
                .project_lead_designation(project)
                .expect("initial state"),
            ProjectLeadDesignation {
                state: ProjectLeadState::Uninitialized,
                seat: None,
            }
        );

        let lead = SeatId::new();
        let provision_command = CommandId::new();
        let first = store
            .ensure_project_lead(provision_command, project, lead)
            .expect("provision lead");
        assert_eq!(first.designation.seat, Some(lead));
        assert!(first.receipt.is_some());
        assert_lead_starts_awake(&store, project, lead);
        let retry = store
            .ensure_project_lead(provision_command, project, lead)
            .expect("replay provision");
        assert_eq!(retry.receipt, first.receipt);
        assert_eq!(retry.designation.seat, Some(lead));

        store
            .transfer_project_lead(CommandId::new(), project, lead, worker)
            .expect("transfer lead designation");
        assert_eq!(
            store
                .project_lead_designation(project)
                .expect("transferred state")
                .seat,
            Some(worker)
        );
        assert!(matches!(
            store.transfer_project_lead(CommandId::new(), project, lead, worker),
            Err(StoreError::ProjectLeadChanged)
        ));

        store
            .revoke_project_lead(CommandId::new(), project, worker)
            .expect("revoke lead");
        assert!(matches!(
            store.ensure_project_lead(CommandId::new(), project, SeatId::new()),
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
            .restore_project_lead(CommandId::new(), project, restored)
            .expect("restore with fresh seat");
        assert_ne!(restored, lead);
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
                .any(|seat| seat.id == lead && seat.role == LEAD_ROLE)
        );
        assert!(
            roster
                .seats
                .iter()
                .any(|seat| seat.id == restored && seat.role == LEAD_ROLE)
        );
        assert_lead_starts_awake(&store, project, restored);
    }
}
