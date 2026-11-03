use super::{
    AcquireSeatControlInput, AcquireSeatControlResult, CommandId, Generation, OptionalExtension,
    ReleaseSeatControlInput, RequestSeatControlInput, SeatControlOutcome, SeatControlReason,
    SeatControlSessionRow, SeatControlStatus, Store, StoreError, Timestamp, Transaction,
    TransactionBehavior, append_control_event, control_outcome_text, control_reason_text,
    current_control_revision, current_occupant_generation, ensure_delivery_paused, parse_id,
    payload_hash, replay_receipt, save_receipt, store_quiescence_blocker, timestamp_text,
    validate_expected_generation, validate_project_seat,
};
use crate::ProjectOperationRef;
use rusqlite::params;

impl Store {
    /// Persists the delivery guard before a Runtime takeover checks for quiescence.
    ///
    /// The operation is replay-first and atomically changes the desired policy to `Paused` while
    /// recording a pending request. It does not grant an input lease or imply that active work has
    /// drained.
    ///
    /// # Errors
    /// Returns an error if the command conflicts with a prior receipt, the seat/generation or
    /// control revision is stale, or the database cannot persist the policy and event atomically.
    pub fn request_seat_control(
        &self,
        command_id: CommandId,
        input: RequestSeatControlInput,
    ) -> Result<super::CommitReceipt, StoreError> {
        // Runtime epoch is process-local invalidation context, not part of the caller's durable
        // command payload. Keeping it out of the hash preserves receipt replay after restart.
        let payload_hash = payload_hash(
            "request_seat_control",
            &(
                input.project,
                input.seat,
                input.expected_generation,
                input.expected_control_revision,
                input.actor,
                input.holder,
            ),
        )?;
        self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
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
            let revision = current_control_revision(&transaction, input.project, input.seat)?;
            if revision != input.expected_control_revision {
                return Err(StoreError::RevisionConflict);
            }
            let existing: Option<(String, String, Option<i64>)> = transaction
                .query_row(
                    "SELECT runtime_epoch,outcome,expected_generation FROM seat_control_sessions WHERE project_id=?1 AND seat_id=?2",
                    params![input.project.to_string(), input.seat.to_string()],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                )
                .optional()?;
            let current_generation = current_occupant_generation(
                &transaction,
                input.seat,
                Timestamp::now(),
            )?;
            if let Some((epoch, outcome, stored_generation)) = existing {
                let stored_generation = stored_generation
                    .map(|value| {
                        Generation::new(u64::try_from(value).map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?)
                            .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))
                    })
                    .transpose()?;
                if epoch == input.runtime_epoch.to_string()
                    && outcome == "acquired"
                    && stored_generation == current_generation
                {
                    return Err(StoreError::ControlBlocked);
                }
            }

            let next_revision = revision.checked_add(1).ok_or(StoreError::MalformedRecord)?;
            transaction.execute(
                "INSERT INTO seat_delivery_controls(project_id,seat_id,desired_policy,control_revision) VALUES(?1,?2,'paused',?3)
                 ON CONFLICT(project_id,seat_id) DO UPDATE SET desired_policy='paused',control_revision=excluded.control_revision",
                params![
                    input.project.to_string(),
                    input.seat.to_string(),
                    i64::try_from(next_revision).map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
                ],
            )?;
            transaction.execute(
                "INSERT INTO seat_control_sessions(project_id,seat_id,request_id,expected_generation,control_revision,holder,runtime_epoch,actor_json,outcome,reason,lease_hash)
                 VALUES(?1,?2,?3,?4,?5,?6,?7,?8,'pending',NULL,NULL)
                 ON CONFLICT(project_id,seat_id) DO UPDATE SET request_id=excluded.request_id,expected_generation=excluded.expected_generation,control_revision=excluded.control_revision,holder=excluded.holder,runtime_epoch=excluded.runtime_epoch,actor_json=excluded.actor_json,outcome='pending',reason=NULL,lease_hash=NULL",
                params![
                    input.project.to_string(),
                    input.seat.to_string(),
                    command_id.to_string(),
                    input.expected_generation.map(|generation| i64::try_from(generation.get()).map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))).transpose()?,
                    i64::try_from(next_revision).map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
                    input.holder.to_string(),
                    input.runtime_epoch.to_string(),
                    serde_json::to_string(&input.actor)?,
                ],
            )?;
            let receipt = append_control_event(
                &transaction,
                command_id,
                input.project,
                input.seat,
                command_id,
                input.expected_generation,
                next_revision,
                Some(input.holder),
                SeatControlOutcome::Pending,
                None,
                input.actor,
            )?;
            save_receipt(&transaction, &payload_hash, &receipt)?;
            transaction.commit()?;
            Ok(receipt)
        })
    }

    /// Acquires an opaque Runtime control lease only after the durable Store is quiescent.
    ///
    /// A blocked attempt is itself recorded and leaves the paused guard in place.
    ///
    /// # Errors
    /// Returns an error if the request, generation, control revision, or lease transition is
    /// stale, the project is not reconciled/quiescent, another operation is active, or the
    /// database cannot persist the outcome and receipt atomically.
    // Keep the established owned command-input API.
    // The quiescence check, revision CAS, event, and receipt form one atomic transition.
    #[allow(
        clippy::needless_pass_by_value,
        clippy::too_many_lines,
        reason = "This replay-first transition hashes its owned input and keeps lease/quiescence validation, revision CAS, event, and receipt atomic."
    )]
    pub fn acquire_seat_control(
        &self,
        command_id: CommandId,
        input: AcquireSeatControlInput,
    ) -> Result<AcquireSeatControlResult, StoreError> {
        let payload_hash = payload_hash(
            "acquire_seat_control",
            &(
                input.project,
                input.seat,
                input.request,
                input.expected_generation,
                input.expected_control_revision,
                input.actor,
                input.holder,
            ),
        )?;
        let replay = self.with_project_gate_status(input.project, |gate_quiescent| {
            self.with_connection(|connection| {
                let transaction =
                    connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
                validate_project_seat(&transaction, input.project, input.seat)?;
                let mut replay =
                    replay_acquire_seat_control(&transaction, command_id, &payload_hash, &input)?;
                if let Some(result) = replay.as_mut() {
                    result.lease_valid &= gate_quiescent;
                    transaction.commit()?;
                }
                Ok(replay)
            })
        })?;
        if let Some(replay) = replay {
            return Ok(replay);
        }
        let transition = || {
            self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            validate_project_seat(&transaction, input.project, input.seat)?;
            if let Some(replay) = replay_acquire_seat_control(
                &transaction,
                command_id,
                &payload_hash,
                &input,
            )? {
                transaction.commit()?;
                return Ok(replay);
            }
            validate_expected_generation(
                &transaction,
                input.seat,
                input.expected_generation,
                Timestamp::now(),
            )?;
            let row: Option<(String, i64, String, String, String)> = transaction
                .query_row(
                    "SELECT request_id,control_revision,holder,runtime_epoch,outcome FROM seat_control_sessions WHERE project_id=?1 AND seat_id=?2",
                    params![input.project.to_string(), input.seat.to_string()],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?)),
                )
                .optional()?;
            let Some((request, revision, holder, epoch, outcome)) = row else {
                return Err(StoreError::InvalidTransition);
            };
            if parse_id::<CommandId>(&request)? != input.request
                || u64::try_from(revision).map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))? != input.expected_control_revision
                || holder != input.holder.to_string()
                || epoch != input.runtime_epoch.to_string()
                || outcome != "pending"
            {
                return Err(StoreError::RevisionConflict);
            }
            let current_revision = current_control_revision(&transaction, input.project, input.seat)?;
            if current_revision != input.expected_control_revision {
                return Err(StoreError::RevisionConflict);
            }
            ensure_delivery_paused(&transaction, input.project, input.seat)?;
            let reason = if input.runtime_quiescent {
                store_quiescence_blocker(&transaction, input.project, input.seat)?
            } else {
                Some(SeatControlReason::ExecutionInFlight)
            };
            let (outcome, lease_hash_text) = if reason.is_some() {
                (SeatControlOutcome::Blocked, None)
            } else {
                (SeatControlOutcome::Acquired, Some(input.lease_hash.as_str().to_owned()))
            };
            let next_revision = input.expected_control_revision.checked_add(1).ok_or(StoreError::MalformedRecord)?;
            let changed = transaction.execute(
                "UPDATE seat_delivery_controls SET control_revision=?3 WHERE project_id=?1 AND seat_id=?2 AND control_revision=?4 AND desired_policy='paused'",
                params![
                    input.project.to_string(),
                    input.seat.to_string(),
                    i64::try_from(next_revision).map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
                    i64::try_from(input.expected_control_revision).map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
                ],
            )?;
            if changed != 1 {
                return Err(StoreError::RevisionConflict);
            }
            let changed = transaction.execute(
                "UPDATE seat_control_sessions SET outcome=?3,reason=?4,lease_hash=?5,control_revision=?8 WHERE project_id=?1 AND seat_id=?2 AND request_id=?6 AND control_revision=?7",
                params![
                    input.project.to_string(),
                    input.seat.to_string(),
                    control_outcome_text(outcome),
                    reason.map(control_reason_text),
                    lease_hash_text,
                    input.request.to_string(),
                    i64::try_from(input.expected_control_revision).map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
                    i64::try_from(next_revision).map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
                ],
            )?;
            if changed != 1 {
                return Err(StoreError::RevisionConflict);
            }
            let receipt = append_control_event(
                &transaction,
                command_id,
                input.project,
                input.seat,
                input.request,
                input.expected_generation,
                next_revision,
                Some(input.holder),
                outcome,
                reason,
                input.actor,
            )?;
            let status = SeatControlStatus {
                command_id,
                receipt: receipt.clone(),
                request: input.request,
                outcome,
                control_revision: next_revision,
                reason,
            };
            save_receipt(&transaction, &payload_hash, &status)?;
            transaction.commit()?;
            Ok(AcquireSeatControlResult {
                lease_valid: outcome == SeatControlOutcome::Acquired,
                status,
            })
        })
        };
        let gate = self.lock_recovery_gate()?;
        let exists = self.with_connection(|connection| {
            Ok(connection.query_row(
                "SELECT EXISTS(SELECT 1 FROM projects WHERE id=?1)",
                [input.project.to_string()],
                |row| row.get::<_, bool>(0),
            )?)
        })?;
        if !exists {
            return Err(StoreError::ProjectNotFound);
        }
        let Some(state) = gate.projects.get(&input.project) else {
            return Err(StoreError::RecoveryRequired);
        };
        if state.admission != crate::recovery_gate::AdmissionState::Ready {
            return Err(if state.recovery.is_some() {
                StoreError::RecoveryInProgress
            } else {
                StoreError::RecoveryRequired
            });
        }
        if state.recovery.is_some() {
            return Err(StoreError::RecoveryInProgress);
        }
        if input.runtime_quiescent && !state.operations.is_empty() {
            return Err(StoreError::RecoveryBlocked);
        }
        transition()
    }

    /// Commits explicit handback, revoking the lease and reopening automatic admission atomically.
    ///
    /// # Errors
    /// Returns an error if the command conflicts with a prior receipt, the seat/generation,
    /// request, lease, or control revision is stale, the operation permit is closed or scoped to
    /// another project, or the database cannot commit the handback.
    // Keep the established owned command-input API.
    // Lease revocation, admission reopening, event, and receipt form one atomic transition.
    #[allow(
        clippy::needless_pass_by_value,
        clippy::too_many_lines,
        reason = "The owned release command feeds replay hashing and combines lease revocation, admission reopening, event, and receipt in one atomic transition."
    )]
    pub fn release_seat_control(
        &self,
        command_id: CommandId,
        input: ReleaseSeatControlInput,
        operation: &ProjectOperationRef,
    ) -> Result<SeatControlStatus, StoreError> {
        if operation.project() != input.project {
            return Err(StoreError::InvalidOperationPermit);
        }
        let payload_hash = payload_hash("release_seat_control", &input)?;
        if !std::sync::Arc::ptr_eq(&self.inner, &operation.inner) {
            return Err(StoreError::InvalidOperationPermit);
        }
        let mut gate = self.lock_recovery_gate()?;
        let state = gate
            .projects
            .get_mut(&input.project)
            .ok_or(StoreError::InvalidOperationPermit)?;
        if state.admission != crate::recovery_gate::AdmissionState::Ready {
            return Err(if state.recovery.is_some() {
                StoreError::RecoveryInProgress
            } else {
                StoreError::RecoveryRequired
            });
        }
        if state.operations.len() != 1 {
            return Err(StoreError::RecoveryBlocked);
        }
        let current = state
            .operations
            .get_mut(&operation.token)
            .filter(|current| current.owner_live)
            .ok_or(StoreError::InvalidOperationPermit)?;
        if current.run.is_some() || current.generation.is_some() {
            return Err(StoreError::InvalidOperationPermit);
        }
        if current.in_flight != 0 {
            return Err(StoreError::OperationNotQuiescent);
        }
        current.in_flight = 1;

        let result = self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            validate_project_seat(&transaction, input.project, input.seat)?;
            if let Some(status) = replay_receipt(&transaction, command_id, &payload_hash)? {
                return Ok(status);
            }
            validate_expected_generation(
                &transaction,
                input.seat,
                input.expected_generation,
                Timestamp::now(),
            )?;
            let row: Option<SeatControlSessionRow> = transaction
                .query_row(
                    "SELECT request_id,expected_generation,control_revision,holder,runtime_epoch,outcome,lease_hash FROM seat_control_sessions WHERE project_id=?1 AND seat_id=?2",
                    params![input.project.to_string(), input.seat.to_string()],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?, row.get(5)?, row.get(6)?)),
                )
                .optional()?;
            let Some((request, expected_generation, revision, holder, epoch, outcome, lease_hash)) = row else {
                return Err(StoreError::StaleFence);
            };
            let stored_generation = expected_generation
                .map(|generation| {
                    Generation::new(u64::try_from(generation).map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?)
                        .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))
                })
                .transpose()?;
            if parse_id::<CommandId>(&request)? != input.request
                || stored_generation != input.expected_generation
                || u64::try_from(revision).map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))? != input.expected_control_revision
                || holder != input.holder.to_string()
                || epoch != input.runtime_epoch.to_string()
                || outcome != "acquired"
                || lease_hash.as_deref() != Some(input.lease_hash.as_str())
            {
                return Err(StoreError::StaleFence);
            }
            let next_revision = input.expected_control_revision.checked_add(1).ok_or(StoreError::MalformedRecord)?;
            let changed = transaction.execute(
                "UPDATE seat_delivery_controls SET desired_policy='automatic',control_revision=?3 WHERE project_id=?1 AND seat_id=?2 AND control_revision=?4",
                params![
                    input.project.to_string(),
                    input.seat.to_string(),
                    i64::try_from(next_revision).map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
                    i64::try_from(input.expected_control_revision).map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
                ],
            )?;
            if changed != 1 {
                return Err(StoreError::RevisionConflict);
            }
            let changed = transaction.execute(
                "UPDATE seat_control_sessions SET control_revision=?3,outcome='released',reason=NULL,lease_hash=NULL WHERE project_id=?1 AND seat_id=?2 AND request_id=?4 AND control_revision=?5",
                params![
                    input.project.to_string(),
                    input.seat.to_string(),
                    i64::try_from(next_revision).map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
                    input.request.to_string(),
                    i64::try_from(input.expected_control_revision).map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
                ],
            )?;
            if changed != 1 {
                return Err(StoreError::RevisionConflict);
            }
            if let Some(generation) = input.expected_generation {
                let expired = transaction.execute(
                    "UPDATE owner_leases SET expires_at=?3 WHERE seat_id=?1 AND generation=?2",
                    params![
                        input.seat.to_string(),
                        i64::try_from(generation.get()).map_err(|source| StoreError::caused(StoreError::StaleFence, source))?,
                        timestamp_text(Timestamp::now()),
                    ],
                )?;
                if expired != 1 {
                    return Err(StoreError::StaleFence);
                }
            }
            let receipt = append_control_event(
                &transaction,
                command_id,
                input.project,
                input.seat,
                input.request,
                input.expected_generation,
                next_revision,
                Some(input.holder),
                SeatControlOutcome::Released,
                None,
                input.actor,
            )?;
            let status = SeatControlStatus {
                command_id,
                receipt: receipt.clone(),
                request: input.request,
                outcome: SeatControlOutcome::Released,
                control_revision: next_revision,
                reason: None,
            };
            save_receipt(&transaction, &payload_hash, &status)?;
            transaction.commit()?;
            Ok(status)
        });

        if let Some(current) = gate
            .projects
            .get_mut(&input.project)
            .and_then(|state| state.operations.get_mut(&operation.token))
        {
            current.in_flight = current.in_flight.saturating_sub(1);
        }
        result
    }
}

fn replay_acquire_seat_control(
    transaction: &Transaction<'_>,
    command_id: CommandId,
    payload_hash: &hull_core::ContentHash,
    input: &AcquireSeatControlInput,
) -> Result<Option<AcquireSeatControlResult>, StoreError> {
    let Some(status) = replay_receipt::<SeatControlStatus>(transaction, command_id, payload_hash)?
    else {
        return Ok(None);
    };
    let lease_valid = transaction.query_row(
        "SELECT EXISTS(SELECT 1 FROM seat_control_sessions
         WHERE project_id=?1 AND seat_id=?2 AND request_id=?3
           AND control_revision=?4 AND outcome='acquired' AND lease_hash=?5)",
        params![
            input.project.to_string(),
            input.seat.to_string(),
            input.request.to_string(),
            i64::try_from(status.control_revision)
                .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
            input.lease_hash.as_str(),
        ],
        |row| row.get::<_, bool>(0),
    )?;
    Ok(Some(AcquireSeatControlResult {
        status,
        lease_valid,
    }))
}
