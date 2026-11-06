use super::{
    Actor, AggregateId, CommandId, CommitReceipt, DeliveryPolicy, DomainEvent, Generation,
    OptionalExtension, ProjectId, Scope, SeatId, Store, StoreError, Timestamp, TransactionBehavior,
    append_event, current_control_revision, empty_receipt, payload_hash, policy_text,
    replay_receipt, save_receipt, timestamp_text,
    validate_expected_generation, validate_project_seat,
};
use rusqlite::params;

impl Store {
    /// Changes the persisted desired policy with occupant-generation and control-revision CAS.
    ///
    /// Exact retries remain idempotent after validating the project and seat. Reopening a paused
    /// seat to automatic delivery only succeeds when durable project recovery blockers are absent.
    ///
    /// # Errors
    /// Returns an error if the project/seat is missing, a precondition conflicts, an automatic
    /// handback is attempted while recovery or work is active, or persistence fails.
    pub fn set_seat_delivery_policy(
        &self,
        command_id: CommandId,
        project: ProjectId,
        seat: SeatId,
        expected_generation: Option<Generation>,
        expected_control_revision: u64,
        policy: DeliveryPolicy,
    ) -> Result<CommitReceipt, StoreError> {
        let payload_hash = payload_hash(
            "set_seat_delivery_policy",
            &(
                project,
                seat,
                expected_generation,
                expected_control_revision,
                policy,
            ),
        )?;
        self.with_connection(|connection| {
                let transaction =
                    connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
                validate_project_seat(&transaction, project, seat)?;
                if let Some(receipt) = replay_receipt(&transaction, command_id, &payload_hash)? {
                    return Ok(receipt);
                }
                validate_expected_generation(
                    &transaction,
                    seat,
                    expected_generation,
                    Timestamp::now(),
                )?;
                let current_policy: Option<String> = transaction
                    .query_row(
                        "SELECT desired_policy FROM seat_delivery_controls WHERE project_id=?1 AND seat_id=?2",
                        params![project.to_string(), seat.to_string()],
                        |row| row.get(0),
                    )
                    .optional()?;
                if policy == DeliveryPolicy::Automatic
                    && current_policy.as_deref() != Some("automatic")
                    && crate::startup_snapshot::project_has_recovery_blockers(&transaction, project)?
                {
                    return Err(StoreError::WorkBlocked);
                }
                let revision = current_control_revision(&transaction, project, seat)?;
                if revision != expected_control_revision {
                    return Err(StoreError::RevisionConflict);
                }
                let unresolved_control: bool = transaction.query_row(
                    "SELECT EXISTS(SELECT 1 FROM seat_control_sessions WHERE project_id=?1 AND seat_id=?2 AND outcome IN ('pending','blocked','acquired'))",
                    params![project.to_string(), seat.to_string()],
                    |row| row.get(0),
                )?;
                if unresolved_control {
                    return Err(StoreError::ControlBlocked);
                }
                let next_revision = revision.checked_add(1).ok_or(StoreError::MalformedRecord)?;
                let revision_sql = i64::try_from(next_revision).map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?;
                transaction.execute(
                    "INSERT INTO seat_delivery_controls(project_id,seat_id,desired_policy,control_revision) VALUES(?1,?2,?3,?4) ON CONFLICT(project_id,seat_id) DO UPDATE SET desired_policy=excluded.desired_policy,control_revision=excluded.control_revision",
                    params![project.to_string(), seat.to_string(), policy_text(policy), revision_sql],
                )?;
                let scope = Scope::new(project, None, None).map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?;
                let cursor = append_event(
                    &transaction,
                    &scope,
                    AggregateId::SeatDeliveryControl(seat),
                    next_revision,
                    command_id,
                    Actor::User,
                    DomainEvent::SeatDeliveryPolicyChanged {
                        seat,
                        policy,
                        control_revision: next_revision,
                    },
                )?;
                let receipt = empty_receipt(command_id, cursor);
                save_receipt(&transaction, &payload_hash, &receipt)?;
                transaction.commit()?;
                Ok(receipt)
        })
    }

}
