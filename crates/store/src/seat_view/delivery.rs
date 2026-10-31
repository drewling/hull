use super::{
    Actor, AggregateId, CommandId, CommitReceipt, DeliveryPolicy, DomainEvent, Generation,
    HeldDeliveryDisposition, HeldDeliveryInput, HeldDeliveryRecord, OptionalExtension, ProjectId,
    RetireHeldDeliveryInput, Scope, SeatId, Store, StoreError, Timestamp, TransactionBehavior,
    append_event, current_control_revision, empty_receipt, payload_hash, policy_text,
    replay_receipt, retirement_reason_text, save_receipt, timestamp_text,
    validate_expected_generation, validate_project_seat,
};
use rusqlite::params;

impl Store {
    /// Changes the persisted desired policy with occupant-generation and control-revision CAS.
    ///
    /// Exact retries remain idempotent after validating the project and seat. Reopening a paused
    /// seat to automatic delivery is serialized with the project gate and only succeeds when the
    /// shared coordinator is Ready and quiescent. Pausing remains available while recovery is
    /// Closing.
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
        self.with_project_gate_status(project, |gate_quiescent| {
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
                    && !gate_quiescent
                {
                    return Err(StoreError::RecoveryBlocked);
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
        })
    }

    /// Persists a held delivery without retaining payload bytes in `SQLite`.
    ///
    /// # Errors
    /// Returns an error if the project/seat is missing, a precondition conflicts, the delivery ID
    /// is already in use, or persistence fails.
    pub fn record_held_delivery(
        &self,
        command_id: CommandId,
        input: HeldDeliveryInput,
    ) -> Result<CommitReceipt, StoreError> {
        let payload_hash = payload_hash("record_held_delivery", &input)?;
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some(receipt) = replay_receipt(&transaction, command_id, &payload_hash)? {
                return Ok(receipt);
            }
            validate_project_seat(&transaction, input.project, input.seat)?;
            validate_expected_generation(
                &transaction,
                input.seat,
                input.expected_generation,
                Timestamp::now(),
            )?;
            let control_revision =
                current_control_revision(&transaction, input.project, input.seat)?;
            if control_revision != input.expected_control_revision {
                return Err(StoreError::RevisionConflict);
            }
            let duplicate: bool = transaction.query_row(
                "SELECT EXISTS(SELECT 1 FROM held_deliveries WHERE id=?1)",
                [input.id.to_string()],
                |row| row.get(0),
            )?;
            if duplicate {
                return Err(StoreError::HeldDeliveryConflict);
            }
            let reserved: bool = transaction.query_row(
                "SELECT EXISTS(SELECT 1 FROM routine_send_operations WHERE held_delivery_id=?1)",
                [input.id.to_string()],
                |row| row.get(0),
            )?;
            if reserved {
                return Err(StoreError::HeldDeliveryConflict);
            }
            let created_at = Timestamp::now();
            let record = HeldDeliveryRecord {
                id: input.id,
                project: input.project,
                seat: input.seat,
                original_generation: input.expected_generation,
                source: input.source,
                payload: input.payload,
                reason: input.reason,
                created_at,
                control_revision,
                revision: 1,
                disposition: HeldDeliveryDisposition::Held,
            };
            let record_json = serde_json::to_string(&record)?;
            let created_at_text = timestamp_text(created_at);
            transaction.execute(
                "INSERT INTO held_deliveries(id,project_id,seat_id,original_generation,source_command_id,created_at,control_revision,revision,disposition,record_json) VALUES(?1,?2,?3,?4,?5,?6,?7,1,'held',?8)",
                params![
                    record.id.to_string(),
                    record.project.to_string(),
                    record.seat.to_string(),
                    record
                        .original_generation
                        .map(|generation| {
                            i64::try_from(generation.get()).map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))
                        })
                        .transpose()?,
                    record.source.command.to_string(),
                    created_at_text,
                    i64::try_from(control_revision).map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
                    record_json,
                ],
            )?;
            let scope = Scope::new(record.project, None, None)
                .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?;
            let cursor = append_event(
                &transaction,
                &scope,
                AggregateId::HeldDelivery(record.id),
                1,
                command_id,
                record.source.actor,
                DomainEvent::HeldDeliveryRecorded { record },
            )?;
            let receipt = empty_receipt(command_id, cursor);
            save_receipt(&transaction, &payload_hash, &receipt)?;
            transaction.commit()?;
            Ok(receipt)
        })
    }

    /// Retires a still-held item with an auditable revision-checked command.
    ///
    /// # Errors
    /// Returns an error if the project/seat/delivery is missing, the item is not held, its revision
    /// conflicts, or persistence fails.
    pub fn retire_held_delivery(
        &self,
        input: RetireHeldDeliveryInput,
    ) -> Result<CommitReceipt, StoreError> {
        let RetireHeldDeliveryInput {
            command_id,
            project,
            seat,
            delivery,
            expected_revision,
            actor,
            reason,
        } = input;
        let payload_hash = payload_hash(
            "retire_held_delivery",
            &(project, seat, delivery, expected_revision, actor, reason),
        )?;
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some(receipt) = replay_receipt(&transaction, command_id, &payload_hash)? {
                super::super::routine_send::reconcile_routine_held_delivery(
                    &transaction,
                    project,
                    delivery,
                    &receipt,
                    super::super::routine_send::RoutineHeldResolution::Retired,
                    None,
                )?;
                transaction.commit()?;
                return Ok(receipt);
            }
            validate_project_seat(&transaction, project, seat)?;
            let row: Option<(i64, String)> = transaction
                .query_row(
                    "SELECT revision,record_json FROM held_deliveries WHERE id=?1 AND project_id=?2 AND seat_id=?3 AND disposition='held'",
                    params![delivery.to_string(), project.to_string(), seat.to_string()],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?;
            let Some((revision, record_json)) = row else {
                let exists: bool = transaction.query_row(
                    "SELECT EXISTS(SELECT 1 FROM held_deliveries WHERE id=?1 AND project_id=?2 AND seat_id=?3)",
                    params![delivery.to_string(), project.to_string(), seat.to_string()],
                    |row| row.get(0),
                )?;
                return Err(if exists { StoreError::InvalidTransition } else { StoreError::HeldDeliveryNotFound });
            };
            if u64::try_from(revision).map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))? != expected_revision {
                return Err(StoreError::RevisionConflict);
            }
            let mut record: HeldDeliveryRecord = serde_json::from_str(&record_json)?;
            let next_revision = expected_revision.checked_add(1).ok_or(StoreError::MalformedRecord)?;
            let at = Timestamp::now();
            record.revision = next_revision;
            record.disposition = HeldDeliveryDisposition::Retired {
                reason,
                actor,
                command: command_id,
                at,
            };
            let updated = transaction.execute(
                "UPDATE held_deliveries SET revision=?2,disposition='retired',retired_reason=?3,retired_actor=?4,disposition_command_id=?5,disposition_at=?6,record_json=?7 WHERE id=?1 AND revision=?8 AND disposition='held'",
                params![
                    delivery.to_string(),
                    i64::try_from(next_revision).map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
                    retirement_reason_text(reason),
                    serde_json::to_string(&actor)?,
                    command_id.to_string(),
                    timestamp_text(at),
                    serde_json::to_string(&record)?,
                    revision,
                ],
            )?;
            if updated != 1 {
                return Err(StoreError::RevisionConflict);
            }
            let scope = Scope::new(project, None, None).map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?;
            let cursor = append_event(
                &transaction,
                &scope,
                AggregateId::HeldDelivery(delivery),
                next_revision,
                command_id,
                actor,
                DomainEvent::HeldDeliveryRetired {
                    delivery,
                    record_revision: next_revision,
                    reason,
                },
            )?;
            let receipt = empty_receipt(command_id, cursor);
            save_receipt(&transaction, &payload_hash, &receipt)?;
            super::super::routine_send::reconcile_routine_held_delivery(
                &transaction,
                project,
                delivery,
                &receipt,
                super::super::routine_send::RoutineHeldResolution::Retired,
                None,
            )?;
            transaction.commit()?;
            Ok(receipt)
        })
    }
}
