use super::{
    Actor, AggregateId, CommandId, CommitReceipt, DomainEvent, OwnerFence, ProjectId, RunId, Scope,
    SeatId, Store, StoreError, Timestamp, append_event, load_run_context, next_aggregate_version,
    payload_hash, project_lead, project_receipt, replay_receipt, save_receipt,
    validate_run_owner_fence, validate_seat_membership,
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

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SetSeatPodInput {
    pub command_id: CommandId,
    pub project: ProjectId,
    pub seat: SeatId,
    pub pod: Option<PodId>,
    pub actor: Actor,
}

impl Store {
    /// Creates a named pod in one project and records its event and command receipt atomically.
    ///
    /// # Errors
    ///
    /// Returns an error for an invalid or duplicate pod name/ID, a missing project, conflicting
    /// command replay, or persistence failure.
    pub fn create_pod(&self, input: CreatePodInput) -> Result<CommitReceipt, StoreError> {
        self.create_pod_inner(input, None)
    }

    /// Creates a pod only if the verified run owner is still the active project lead.
    ///
    /// # Errors
    /// Returns an error if the run fence is stale, the project lead changed, or the command fails.
    pub fn create_pod_for_lead(
        &self,
        input: CreatePodInput,
        run: RunId,
        fence: OwnerFence,
    ) -> Result<CommitReceipt, StoreError> {
        self.create_pod_inner(input, Some((run, fence)))
    }

    fn create_pod_inner(
        &self,
        input: CreatePodInput,
        lead_run: Option<(RunId, OwnerFence)>,
    ) -> Result<CommitReceipt, StoreError> {
        let hash = payload_hash(
            "create_pod.v1",
            &(input.project, input.pod, &input.name, input.actor),
        )?;
        let created_at = Timestamp::now();
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some(receipt) = replay_receipt(&transaction, input.command_id, &hash)? {
                return Ok(receipt);
            }
            validate_lead_mutation(&transaction, input.project, input.actor, lead_run)?;
            if let Actor::Seat(actor_seat) = input.actor {
                validate_seat_membership(&transaction, input.project, actor_seat)?;
            }
            if !valid_pod_name(&input.name) {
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
            save_receipt(&transaction, &hash, &receipt)?;
            transaction.commit()?;
            Ok(receipt)
        })
    }

    /// Renames a project-local pod and records its event and command receipt atomically.
    ///
    /// # Errors
    ///
    /// Returns an error when the pod is outside the project, the name is invalid or already used
    /// in the project, the command replay conflicts, or persistence fails.
    pub fn rename_pod(&self, input: RenamePodInput) -> Result<CommitReceipt, StoreError> {
        self.rename_pod_inner(input, None)
    }

    /// Renames a pod only if the verified run owner is still the active project lead.
    ///
    /// # Errors
    /// Returns an error if the run fence is stale, the project lead changed, or the command fails.
    pub fn rename_pod_for_lead(
        &self,
        input: RenamePodInput,
        run: RunId,
        fence: OwnerFence,
    ) -> Result<CommitReceipt, StoreError> {
        self.rename_pod_inner(input, Some((run, fence)))
    }

    fn rename_pod_inner(
        &self,
        input: RenamePodInput,
        lead_run: Option<(RunId, OwnerFence)>,
    ) -> Result<CommitReceipt, StoreError> {
        let hash = payload_hash(
            "rename_pod.v1",
            &(input.project, input.pod, &input.name, input.actor),
        )?;
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some(receipt) = replay_receipt(&transaction, input.command_id, &hash)? {
                return Ok(receipt);
            }
            validate_lead_mutation(&transaction, input.project, input.actor, lead_run)?;
            if let Actor::Seat(actor_seat) = input.actor {
                validate_seat_membership(&transaction, input.project, actor_seat)?;
            }
            if !valid_pod_name(&input.name) {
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
                save_receipt(&transaction, &hash, &receipt)?;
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
            save_receipt(&transaction, &hash, &receipt)?;
            transaction.commit()?;
            Ok(receipt)
        })
    }

    /// Assigns or moves a seat to a project-local pod; None places it in Ungrouped.
    ///
    /// # Errors
    ///
    /// Returns an error when the seat or pod is outside the project, the command replay conflicts,
    /// or persistence fails.
    pub fn set_seat_pod(&self, input: SetSeatPodInput) -> Result<CommitReceipt, StoreError> {
        self.set_seat_pod_inner(input, None)
    }

    /// Assigns a seat only if the verified run owner is still the active project lead.
    ///
    /// # Errors
    /// Returns an error if the run fence is stale, the project lead changed, or the command fails.
    pub fn set_seat_pod_for_lead(
        &self,
        input: SetSeatPodInput,
        run: RunId,
        fence: OwnerFence,
    ) -> Result<CommitReceipt, StoreError> {
        self.set_seat_pod_inner(input, Some((run, fence)))
    }

    fn set_seat_pod_inner(
        &self,
        input: SetSeatPodInput,
        lead_run: Option<(RunId, OwnerFence)>,
    ) -> Result<CommitReceipt, StoreError> {
        let hash = payload_hash(
            "set_seat_pod.v1",
            &(input.project, input.seat, input.pod, input.actor),
        )?;
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some(receipt) = replay_receipt(&transaction, input.command_id, &hash)? {
                return Ok(receipt);
            }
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
                save_receipt(&transaction, &hash, &receipt)?;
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
            save_receipt(&transaction, &hash, &receipt)?;
            transaction.commit()?;
            Ok(receipt)
        })
    }
}

pub(super) fn validate_lead_mutation(
    transaction: &rusqlite::Transaction<'_>,
    project: ProjectId,
    actor: Actor,
    lead_run: Option<(RunId, OwnerFence)>,
) -> Result<(), StoreError> {
    let Some((run, fence)) = lead_run else {
        return Ok(());
    };
    if actor != Actor::Seat(fence.seat) {
        return Err(StoreError::ProjectLeadUnavailable);
    }
    validate_run_owner_fence(transaction, run, fence)?;
    let context = load_run_context(transaction, run)?;
    if context.scope.project() != project
        || !project_lead::lead_matches(transaction, project, fence.seat)?
    {
        return Err(StoreError::ProjectLeadUnavailable);
    }
    Ok(())
}

pub(super) fn migrate(connection: &mut rusqlite::Connection) -> Result<(), StoreError> {
    let version: i64 = connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
    if version >= 29 {
        return Ok(());
    }
    if version != 28 {
        return Err(StoreError::MalformedRecord);
    }
    let transaction = connection.transaction_with_behavior(TransactionBehavior::Exclusive)?;
    transaction.execute_batch(
        "CREATE TABLE pods(
             id TEXT PRIMARY KEY,
             project_id TEXT NOT NULL REFERENCES projects(id),
             name TEXT NOT NULL,
             created_at TEXT NOT NULL,
             UNIQUE(project_id,name)
         );
         CREATE INDEX pods_by_project_created ON pods(project_id,created_at,id);
         ALTER TABLE seats ADD COLUMN pod_id TEXT REFERENCES pods(id);
         CREATE INDEX seats_by_project_pod ON seats(project_id,pod_id,created_at,id);
         PRAGMA user_version=29;",
    )?;
    transaction.commit()?;
    Ok(())
}

fn valid_pod_name(name: &str) -> bool {
    !name.trim().is_empty() && name.chars().count() <= 128 && !name.chars().any(char::is_control)
}

fn timestamp_text(timestamp: Timestamp) -> String {
    timestamp
        .as_utc()
        .to_rfc3339_opts(chrono::SecondsFormat::Nanos, true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::CreateMissionInput;
    use crate::CreateSliceInput;

    fn create_project_with_seat(
        store: &Store,
        project_name: &str,
        seat_name: &str,
        role: &str,
    ) -> (ProjectId, SeatId) {
        let project = ProjectId::new();
        let seat = SeatId::new();
        store
            .create_project(CommandId::new(), project, project_name)
            .unwrap();
        store
            .create_seat(CommandId::new(), project, seat, seat_name, role)
            .unwrap();
        (project, seat)
    }

    fn create_test_pod(store: &Store, project: ProjectId, seat: SeatId, name: &str) -> PodId {
        let pod = PodId::new();
        store
            .create_pod(CreatePodInput {
                command_id: CommandId::new(),
                project,
                pod,
                name: name.to_owned(),
                actor: Actor::Seat(seat),
            })
            .unwrap();
        pod
    }

    fn create_test_mission(
        store: &Store,
        project: ProjectId,
        mission: hull_core::MissionId,
        name: &str,
    ) {
        store
            .create_mission(CreateMissionInput {
                command_id: CommandId::new(),
                project,
                mission,
                name: name.to_owned(),
                goal: None,
                done_condition: None,
            })
            .unwrap();
    }

    #[test]
    #[allow(
        clippy::too_many_lines,
        reason = "One Store lifecycle test protects command replay, membership transitions, scope rejection, and reopen persistence as a connected contract."
    )]
    fn pod_membership_commands_replay_and_persist_project_local_assignments() {
        let directory = tempfile::tempdir().unwrap();
        let database = directory.path().join("team-composition.sqlite3");
        let store = Store::open(&database).unwrap();
        let project = ProjectId::new();
        let other_project = ProjectId::new();
        store
            .create_project(CommandId::new(), project, "Team project")
            .unwrap();
        store
            .create_project(CommandId::new(), other_project, "Other project")
            .unwrap();
        let seat = SeatId::new();
        let other_seat = SeatId::new();
        store
            .create_seat(CommandId::new(), project, seat, "Builder", "builder")
            .unwrap();
        store
            .create_seat(
                CommandId::new(),
                other_project,
                other_seat,
                "Other",
                "builder",
            )
            .unwrap();

        let first_pod = PodId::new();
        let second_pod = PodId::new();
        let foreign_pod = PodId::new();
        let create_first = CreatePodInput {
            command_id: CommandId::new(),
            project,
            pod: first_pod,
            name: "Core".to_owned(),
            actor: Actor::Seat(seat),
        };
        let first_receipt = store.create_pod(create_first.clone()).unwrap();
        assert_eq!(store.create_pod(create_first).unwrap(), first_receipt);
        assert!(matches!(
            store.create_pod(CreatePodInput {
                command_id: CommandId::new(),
                project,
                pod: PodId::new(),
                name: "Foreign actor attempt".to_owned(),
                actor: Actor::Seat(other_seat),
            }),
            Err(StoreError::SeatNotFound)
        ));
        store
            .create_pod(CreatePodInput {
                command_id: CommandId::new(),
                project,
                pod: second_pod,
                name: "Review".to_owned(),
                actor: Actor::Seat(seat),
            })
            .unwrap();
        store
            .create_pod(CreatePodInput {
                command_id: CommandId::new(),
                project: other_project,
                pod: foreign_pod,
                name: "Foreign".to_owned(),
                actor: Actor::Seat(other_seat),
            })
            .unwrap();

        let assign_command = CommandId::new();
        let assignment = SetSeatPodInput {
            command_id: assign_command,
            project,
            seat,
            pod: Some(first_pod),
            actor: Actor::Seat(seat),
        };
        let assignment_receipt = store.set_seat_pod(assignment).unwrap();
        assert_eq!(store.set_seat_pod(assignment).unwrap(), assignment_receipt);
        assert!(matches!(
            store.set_seat_pod(SetSeatPodInput {
                command_id: assign_command,
                project,
                seat,
                pod: Some(second_pod),
                actor: Actor::Seat(seat),
            }),
            Err(StoreError::CommandPayloadConflict)
        ));
        assert_eq!(
            store.project_roster(project, 10).unwrap().seats[0].pod,
            Some(first_pod)
        );
        store
            .set_seat_pod(SetSeatPodInput {
                command_id: CommandId::new(),
                project,
                seat,
                pod: Some(second_pod),
                actor: Actor::Seat(seat),
            })
            .unwrap();
        assert_eq!(
            store.project_roster(project, 10).unwrap().seats[0].pod,
            Some(second_pod)
        );
        store
            .set_seat_pod(SetSeatPodInput {
                command_id: CommandId::new(),
                project,
                seat,
                pod: None,
                actor: Actor::Seat(seat),
            })
            .unwrap();
        assert!(matches!(
            store.set_seat_pod(SetSeatPodInput {
                command_id: CommandId::new(),
                project,
                seat,
                pod: Some(foreign_pod),
                actor: Actor::Seat(seat),
            }),
            Err(StoreError::PodNotFound)
        ));
        assert!(matches!(
            store.set_seat_pod(SetSeatPodInput {
                command_id: CommandId::new(),
                project,
                seat: other_seat,
                pod: Some(first_pod),
                actor: Actor::Seat(other_seat),
            }),
            Err(StoreError::SeatNotFound)
        ));
        assert!(matches!(
            store.set_seat_pod(SetSeatPodInput {
                command_id: CommandId::new(),
                project,
                seat,
                pod: Some(first_pod),
                actor: Actor::Seat(other_seat),
            }),
            Err(StoreError::SeatNotFound)
        ));

        drop(store);
        let reopened = Store::open(&database).unwrap();
        let roster = reopened.project_roster(project, 10).unwrap();
        assert_eq!(roster.pods.len(), 2);
        assert_eq!(roster.pods[0].id, first_pod);
        assert_eq!(roster.pods[1].id, second_pod);
        assert_eq!(roster.seats.len(), 1);
        assert_eq!(roster.seats[0].pod, None);
        let other_roster = reopened.project_roster(other_project, 10).unwrap();
        assert_eq!(other_roster.pods.len(), 1);
        assert_eq!(other_roster.pods[0].id, foreign_pod);
        assert_eq!(other_roster.seats[0].pod, None);
    }

    #[test]
    #[allow(
        clippy::too_many_lines,
        reason = "One Store lifecycle test protects rename atomicity, replay/no-op receipts, project scope, and the emitted event contract."
    )]
    fn pod_rename_is_project_scoped_and_replay_safe() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(directory.path().join("team-composition.sqlite3")).unwrap();
        let (project, seat) = create_project_with_seat(&store, "Team project", "Lead", "lead");
        let (other_project, other_seat) =
            create_project_with_seat(&store, "Other project", "Other", "worker");
        let pod = create_test_pod(&store, project, seat, "Core");
        let _duplicate_name_pod = create_test_pod(&store, project, seat, "Review");
        let foreign_pod = create_test_pod(&store, other_project, other_seat, "Foreign");

        let command_id = CommandId::new();
        let rename = RenamePodInput {
            command_id,
            project,
            pod,
            name: "Platform".to_owned(),
            actor: Actor::Seat(seat),
        };
        let receipt = store.rename_pod(rename.clone()).unwrap();
        assert!(receipt.first_cursor.is_some());
        assert_eq!(receipt.last_cursor, receipt.first_cursor);
        assert_eq!(store.rename_pod(rename.clone()).unwrap(), receipt);
        assert!(matches!(
            store.rename_pod(RenamePodInput {
                name: "Changed payload".to_owned(),
                ..rename.clone()
            }),
            Err(StoreError::CommandPayloadConflict)
        ));
        assert!(matches!(
            store.rename_pod(RenamePodInput {
                command_id: CommandId::new(),
                name: "Review".to_owned(),
                ..rename.clone()
            }),
            Err(StoreError::PodNameAlreadyExists)
        ));
        assert!(matches!(
            store.rename_pod(RenamePodInput {
                command_id: CommandId::new(),
                name: "  \n".to_owned(),
                ..rename.clone()
            }),
            Err(StoreError::InvalidPodName)
        ));
        assert!(matches!(
            store.rename_pod(RenamePodInput {
                command_id: CommandId::new(),
                project,
                pod: foreign_pod,
                name: "Moved across projects".to_owned(),
                actor: Actor::Seat(seat),
            }),
            Err(StoreError::PodNotFound)
        ));
        assert!(matches!(
            store.rename_pod(RenamePodInput {
                command_id: CommandId::new(),
                actor: Actor::Seat(other_seat),
                ..rename.clone()
            }),
            Err(StoreError::SeatNotFound)
        ));

        let no_op = store
            .rename_pod(RenamePodInput {
                command_id: CommandId::new(),
                ..rename
            })
            .unwrap();
        assert_eq!(no_op.first_cursor, None);
        assert_eq!(no_op.last_cursor, None);
        let roster = store.project_roster(project, 10).unwrap();
        assert_eq!(
            roster
                .pods
                .iter()
                .find(|record| record.id == pod)
                .unwrap()
                .name,
            "Platform"
        );

        let events = store
            .events_after(project, hull_core::EventCursor::ZERO, 20)
            .unwrap();
        let rename_events: Vec<_> = events
            .events
            .iter()
            .filter(|event| {
                event.aggregate == AggregateId::Pod(pod)
                    && matches!(
                        &event.event,
                        DomainEvent::PodRenamed { pod: event_pod, name }
                            if *event_pod == pod && name == "Platform"
                    )
            })
            .collect();
        assert_eq!(rename_events.len(), 1);
        assert_eq!(rename_events[0].aggregate_version, 2);
        assert_eq!(rename_events[0].correlation, command_id);
        assert_eq!(rename_events[0].cursor, receipt.first_cursor.unwrap());
        assert_eq!(rename_events[0].actor, Actor::Seat(seat));
        assert_eq!(
            rename_events[0]
                .scope
                .project_scope()
                .map(hull_core::Scope::project),
            Some(project)
        );

        drop(store);
        let reopened = Store::open(directory.path().join("team-composition.sqlite3")).unwrap();
        assert_eq!(
            reopened
                .project_roster(project, 10)
                .unwrap()
                .pods
                .iter()
                .find(|record| record.id == pod)
                .unwrap()
                .name,
            "Platform"
        );
    }

    struct LeadRunAuthority {
        run: RunId,
        attempt: hull_core::AttemptId,
        fence: OwnerFence,
        operation: crate::ProjectOperationPermit,
        operation_ref: crate::ProjectOperationRef,
    }

    fn lead_run_authority(store: &Store, project: ProjectId, lead: SeatId) -> LeadRunAuthority {
        let task = hull_core::TaskId::new();
        store
            .create_task(
                CommandId::new(),
                project,
                task,
                "Manage the team",
                hull_core::QueueItemId::new(),
                lead,
            )
            .unwrap();
        let operation = store.begin_project_operation(project).unwrap();
        let operation_ref = operation.as_ref();
        let fence = store
            .acquire_owner(
                lead,
                "lead-authority-test",
                Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(5)),
                &operation_ref,
            )
            .unwrap()
            .fence;
        let source_revision = hull_core::SourceRevision::new(
            hull_core::ProjectRelativePath::new("instructions.md").unwrap(),
            hull_core::ContentHash::sha256(b"instructions"),
        );
        let run = RunId::new();
        store
            .begin_run(
                CommandId::new(),
                hull_core::RunContext::new(
                    run,
                    task,
                    Scope::new(project, None, None).unwrap(),
                    fence,
                    vec![source_revision.clone()],
                ),
                &operation_ref,
            )
            .unwrap();
        let attempt = hull_core::AttemptId::new();
        store
            .start_attempt(
                CommandId::new(),
                run,
                attempt,
                hull_core::AttemptRouteSnapshot {
                    provider: "fixture".into(),
                    route: "fixture-route".into(),
                    model: "fixture-model".into(),
                    source_revision,
                    credential_ref: None,
                },
                fence,
                &operation_ref,
            )
            .unwrap();
        LeadRunAuthority {
            run,
            attempt,
            fence,
            operation,
            operation_ref,
        }
    }

    fn create_lead_project(store: &Store, project: ProjectId, lead: SeatId) {
        store
            .create_project(CommandId::new(), project, "Lead authority test")
            .unwrap();
        store
            .ensure_project_lead(CommandId::new(), project, lead)
            .unwrap();
    }

    fn lead_slice_input(
        project: ProjectId,
        mission: hull_core::MissionId,
        name: &str,
    ) -> CreateSliceInput {
        CreateSliceInput {
            command_id: CommandId::new(),
            parent: Scope::new(project, Some(mission), None).unwrap(),
            slice: hull_core::SliceId::new(),
            name: name.to_owned(),
        }
    }

    #[test]
    fn revoked_lead_cannot_mutate_pod_after_effect_intent() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(directory.path().join("team-composition.sqlite3")).unwrap();
        let project = ProjectId::new();
        let lead = SeatId::new();
        create_lead_project(&store, project, lead);
        let authority = lead_run_authority(&store, project, lead);
        store
            .record_project_lead_effect_intent(
                CommandId::new(),
                authority.run,
                authority.attempt,
                hull_core::EffectId::new(),
                hull_core::ToolCallId::new(),
                "project.create_pod",
                hull_core::ContentHash::sha256(br#"{"name":"Late pod"}"#),
                authority.fence,
                &authority.operation_ref,
                project,
            )
            .unwrap();
        store
            .revoke_project_lead(CommandId::new(), project, lead)
            .unwrap();
        assert!(matches!(
            store.create_pod_for_lead(
                CreatePodInput {
                    command_id: CommandId::new(),
                    project,
                    pod: PodId::new(),
                    name: "Late pod".to_owned(),
                    actor: Actor::Seat(lead),
                },
                authority.run,
                authority.fence,
            ),
            Err(StoreError::ProjectLeadUnavailable)
        ));
        assert_eq!(store.project_roster(project, 10).unwrap().pods, Vec::new());
    }

    #[test]
    fn lead_mission_creation_replays_after_store_reopen() {
        let directory = tempfile::tempdir().unwrap();
        let store_path = directory.path().join("team-composition.sqlite3");
        let store = Store::open(&store_path).unwrap();
        let project = ProjectId::new();
        let lead = SeatId::new();
        create_lead_project(&store, project, lead);
        let authority = lead_run_authority(&store, project, lead);
        store
            .record_project_lead_effect_intent(
                CommandId::new(),
                authority.run,
                authority.attempt,
                hull_core::EffectId::new(),
                hull_core::ToolCallId::new(),
                "project.create_mission",
                hull_core::ContentHash::sha256(br#"{"name":"Lead mission"}"#),
                authority.fence,
                &authority.operation_ref,
                project,
            )
            .unwrap();
        let mission_input = CreateMissionInput {
            command_id: CommandId::new(),
            project,
            mission: hull_core::MissionId::new(),
            name: "Lead mission".to_owned(),
            goal: None,
            done_condition: None,
        };
        let mission_receipt = store
            .create_mission_for_lead(mission_input.clone(), authority.run, authority.fence)
            .unwrap();
        let run = authority.run;
        let fence = authority.fence;
        drop(authority.operation);
        drop(store);
        let store = Store::open(&store_path).unwrap();
        assert_eq!(
            store
                .create_mission_for_lead(mission_input.clone(), run, fence)
                .unwrap(),
            mission_receipt
        );
        assert!(matches!(
            store.create_mission_for_lead(
                CreateMissionInput {
                    name: "Changed mission".to_owned(),
                    ..mission_input.clone()
                },
                run,
                fence,
            ),
            Err(StoreError::CommandPayloadConflict)
        ));
        let event = store
            .events_after(project, hull_core::EventCursor::ZERO, 20)
            .unwrap()
            .events
            .into_iter()
            .find(|event| event.aggregate == AggregateId::Mission(mission_input.mission))
            .expect("lead mission creation must be recorded");
        assert_eq!(event.actor, Actor::Seat(lead));

        store
            .revoke_project_lead(CommandId::new(), project, lead)
            .unwrap();
        assert!(matches!(
            store.create_mission_for_lead(
                CreateMissionInput {
                    command_id: CommandId::new(),
                    project,
                    mission: hull_core::MissionId::new(),
                    name: "Late mission".to_owned(),
                    goal: None,
                    done_condition: None,
                },
                run,
                fence,
            ),
            Err(StoreError::ProjectLeadUnavailable)
        ));
        assert_eq!(
            store
                .project_mission_snapshot(project)
                .unwrap()
                .missions
                .len(),
            1
        );
    }

    #[test]
    fn lead_slice_creation_checks_parent_fence_and_replays_with_seat_attribution() {
        let directory = tempfile::tempdir().unwrap();
        let store_path = directory.path().join("team-composition.sqlite3");
        let store = Store::open(&store_path).unwrap();
        let project = ProjectId::new();
        let other_project = ProjectId::new();
        let lead = SeatId::new();
        create_lead_project(&store, project, lead);
        store
            .create_project(CommandId::new(), other_project, "Other project")
            .unwrap();
        let mission = hull_core::MissionId::new();
        let other_mission = hull_core::MissionId::new();
        create_test_mission(&store, project, mission, "Lead mission");
        create_test_mission(&store, other_project, other_mission, "Other mission");
        let authority = lead_run_authority(&store, project, lead);
        assert!(
            store
                .create_slice_for_lead(
                    lead_slice_input(project, mission, "Stale run slice"),
                    RunId::new(),
                    authority.fence,
                )
                .is_err()
        );
        let input = lead_slice_input(project, mission, "Lead slice");
        let receipt = store
            .create_slice_for_lead(input.clone(), authority.run, authority.fence)
            .unwrap();
        assert_eq!(
            store
                .create_slice_for_lead(input.clone(), authority.run, authority.fence)
                .unwrap(),
            receipt
        );
        assert!(matches!(
            store.create_slice_for_lead(
                CreateSliceInput {
                    name: "Changed slice".to_owned(),
                    ..input.clone()
                },
                authority.run,
                authority.fence,
            ),
            Err(StoreError::CommandPayloadConflict)
        ));
        assert!(matches!(
            store.create_slice_for_lead(
                lead_slice_input(other_project, other_mission, "Foreign slice"),
                authority.run,
                authority.fence,
            ),
            Err(StoreError::ProjectLeadUnavailable)
        ));
        let event = store
            .events_after(project, hull_core::EventCursor::ZERO, 30)
            .unwrap()
            .events
            .into_iter()
            .find(|event| event.aggregate == AggregateId::Slice(input.slice))
            .expect("lead slice creation must be recorded");
        assert_eq!(event.actor, Actor::Seat(lead));

        let run = authority.run;
        let fence = authority.fence;
        drop(authority.operation);
        drop(store);
        let store = Store::open(&store_path).unwrap();
        assert_eq!(
            store
                .create_slice_for_lead(input.clone(), run, fence)
                .unwrap(),
            receipt
        );
        store
            .revoke_project_lead(CommandId::new(), project, lead)
            .unwrap();
        assert!(matches!(
            store.create_slice_for_lead(
                lead_slice_input(project, mission, "Late slice"),
                run,
                fence
            ),
            Err(StoreError::ProjectLeadUnavailable)
        ));
    }

    #[test]
    fn lead_slice_creation_rejects_mission_from_another_project() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(directory.path().join("team-composition.sqlite3")).unwrap();
        let project = ProjectId::new();
        let other_project = ProjectId::new();
        let lead = SeatId::new();
        create_lead_project(&store, project, lead);
        store
            .create_project(CommandId::new(), other_project, "Other project")
            .unwrap();
        let other_mission = hull_core::MissionId::new();
        store
            .create_mission(crate::CreateMissionInput {
                command_id: CommandId::new(),
                project: other_project,
                mission: other_mission,
                name: "Other mission".to_owned(),
                goal: None,
                done_condition: None,
            })
            .unwrap();
        let authority = lead_run_authority(&store, project, lead);
        let before = store
            .events_after(project, hull_core::EventCursor::ZERO, 10)
            .unwrap();

        assert!(matches!(
            store.create_slice_for_lead(
                CreateSliceInput {
                    command_id: CommandId::new(),
                    parent: Scope::new(project, Some(other_mission), None).unwrap(),
                    slice: hull_core::SliceId::new(),
                    name: "Foreign mission slice".to_owned(),
                },
                authority.run,
                authority.fence,
            ),
            Err(StoreError::MissionNotFound)
        ));
        assert_eq!(
            store
                .events_after(project, hull_core::EventCursor::ZERO, 10)
                .unwrap(),
            before
        );
    }
}
