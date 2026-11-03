use super::{
    CommandId, CommitReceipt, Generation, HumanControlLease, OptionalExtension, OwnerFence,
    ProjectId, ProjectOperationRef, SeatId, Store, StoreError, Timestamp, Transaction,
    TransactionBehavior, params, parse_id, parse_timestamp, payload_hash, replay_receipt,
    save_receipt, validate_fence,
};

impl Store {
    /// Sets or revokes the project-scoped human-control pause marker using an expected revision.
    ///
    /// Setting a lease pauses selected automatic admissions but does not establish worker
    /// quiescence or grant exclusive human custody. Revoking the marker can reopen automatic work,
    /// so it requires a valid counted operation and holds the Ready gate through the durable
    /// commit. It does not claim quiescence; use the seat-control custody API for that.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::RecoveryRequired`] or [`StoreError::InvalidOperationPermit`] when
    /// the operation capability is closed or does not match the seat's project. Revocation also
    /// returns [`StoreError::RecoveryRequired`] or [`StoreError::RecoveryInProgress`] if the
    /// project is not Ready at commit authorization. Returns
    /// [`StoreError::RevisionConflict`] for a stale control revision, [`StoreError::StaleFence`]
    /// for an expired lease or invalid owner generation, or a project/database error.
    #[allow(clippy::needless_pass_by_value, clippy::too_many_lines)]
    pub fn set_human_control_lease(
        &self,
        command_id: CommandId,
        project: ProjectId,
        seat: SeatId,
        expected_revision: u64,
        lease: Option<HumanControlLease>,
        operation: &ProjectOperationRef,
    ) -> Result<CommitReceipt, StoreError> {
        let payload_hash = payload_hash(
            "set_human_control_lease",
            &(project, seat, expected_revision, &lease),
        )?;
        let transition = || {
            self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let exists: bool = transaction.query_row(
                "SELECT EXISTS(SELECT 1 FROM projects WHERE id=?1)",
                [project.to_string()],
                |row| row.get(0),
            )?;
            if !exists {
                return Err(StoreError::ProjectNotFound);
            }
            let seat_project: Option<String> = transaction
                .query_row(
                    "SELECT project_id FROM seats WHERE id=?1",
                    [seat.to_string()],
                    |row| row.get(0),
                )
                .optional()?;
            if let Some(seat_project) = seat_project
                && parse_id::<ProjectId>(&seat_project)? != project
            {
                return Err(StoreError::InvalidOperationPermit);
            }
            if lease
                .as_ref()
                .is_some_and(|value| value.project != project || value.seat != seat)
            {
                return Err(StoreError::WrongOwner);
            }
            if let Some(receipt) = replay_receipt(&transaction, command_id, &payload_hash)? {
                return Ok(receipt);
            }
            let stored: Option<(Option<i64>, i64, Option<String>)> = transaction
                .query_row(
                    "SELECT generation,control_revision,expires_at FROM human_control_state
                     WHERE project_id=?1 AND seat_id=?2",
                    params![project.to_string(), seat.to_string()],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                )
                .optional()?;
            let stored_revision = stored
                .as_ref()
                .map(|(_, revision, _)| u64::try_from(*revision).map_err(|source| StoreError::caused(StoreError::MalformedRecord, source)))
                .transpose()?
                .unwrap_or(0);
            if stored_revision != expected_revision {
                return Err(StoreError::RevisionConflict);
            }
            if lease
                .as_ref()
                .is_some_and(|value| value.expires_at.as_utc() <= chrono::Utc::now())
            {
                return Err(StoreError::StaleFence);
            }
            let next_revision = expected_revision
                .checked_add(1)
                .ok_or(StoreError::MalformedRecord)?;
            let next_revision_sql =
                i64::try_from(next_revision).map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?;
            if let Some(lease) = &lease {
                if lease.control_revision != next_revision {
                    return Err(StoreError::RevisionConflict);
                }
                validate_fence(
                    &transaction,
                    OwnerFence::new(seat, lease.generation),
                )?;
                transaction.execute(
                    "INSERT INTO human_control_state(project_id,seat_id,generation,control_revision,expires_at)
                     VALUES(?1,?2,?3,?4,?5)
                     ON CONFLICT(project_id,seat_id) DO UPDATE SET generation=excluded.generation,
                        control_revision=excluded.control_revision,expires_at=excluded.expires_at",
                    params![
                        project.to_string(),
                        seat.to_string(),
                        i64::try_from(lease.generation.get()).map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
                        i64::try_from(lease.control_revision).map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
                        lease.expires_at.as_utc().to_rfc3339(),
                    ],
                )?;
            } else {
                let expected_revision_sql =
                    i64::try_from(expected_revision).map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?;
                if stored.is_some() {
                    let changed = transaction.execute(
                        "UPDATE human_control_state SET control_revision=?3,expires_at=NULL
                         WHERE project_id=?1 AND seat_id=?2 AND control_revision=?4",
                        params![project.to_string(), seat.to_string(), next_revision_sql, expected_revision_sql],
                    )?;
                    if changed != 1 {
                        return Err(StoreError::RevisionConflict);
                    }
                } else {
                    transaction.execute(
                        "INSERT INTO human_control_state(project_id,seat_id,generation,control_revision,expires_at)
                         VALUES(?1,?2,NULL,?3,NULL)",
                        params![project.to_string(), seat.to_string(), next_revision_sql],
                    )?;
                }
            }
            let receipt = CommitReceipt {
                command_id,
                first_cursor: None,
                last_cursor: None,
                task: None,
                queue_item: None,
            };
            save_receipt(&transaction, &payload_hash, &receipt)?;
            transaction.commit()?;
            Ok(receipt)
        })
        };
        if lease.is_some() {
            let _operation_use = operation.enter(self, project)?;
            transition()
        } else {
            if !std::sync::Arc::ptr_eq(&self.inner, &operation.inner)
                || operation.project() != project
            {
                return Err(StoreError::InvalidOperationPermit);
            }
            let mut gate = self.lock_recovery_gate()?;
            let state = gate
                .projects
                .get_mut(&project)
                .ok_or(StoreError::InvalidOperationPermit)?;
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
            let current = state
                .operations
                .get_mut(&operation.token)
                .filter(|current| current.owner_live)
                .ok_or(StoreError::InvalidOperationPermit)?;
            current.in_flight = current
                .in_flight
                .checked_add(1)
                .ok_or(StoreError::RecoveryTokenExhausted)?;

            let result = transition();

            if let Some(current) = gate
                .projects
                .get_mut(&project)
                .and_then(|state| state.operations.get_mut(&operation.token))
            {
                current.in_flight = current.in_flight.saturating_sub(1);
            }
            result
        }
    }

    /// Returns a human-control lease only while it is active at `now`.
    ///
    /// # Errors
    ///
    /// Returns a database, malformed-record, or timestamp parsing error.
    pub fn human_control_lease(
        &self,
        project: ProjectId,
        seat: SeatId,
        now: Timestamp,
    ) -> Result<Option<HumanControlLease>, StoreError> {
        self.with_connection(|connection| {
            let row: Option<(Option<i64>, i64, Option<String>)> = connection
                .query_row(
                    "SELECT generation,control_revision,expires_at FROM human_control_state
                     WHERE project_id=?1 AND seat_id=?2 AND expires_at IS NOT NULL",
                    params![project.to_string(), seat.to_string()],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                )
                .optional()?;
            let Some((Some(generation), control_revision, Some(expires_at))) = row else {
                return Ok(None);
            };
            let expires_at = parse_timestamp(&expires_at)?;
            if expires_at.as_utc() <= now.as_utc() {
                return Ok(None);
            }
            Ok(Some(HumanControlLease {
                project,
                seat,
                generation: Generation::new(
                    u64::try_from(generation).map_err(|source| {
                        StoreError::caused(StoreError::MalformedRecord, source)
                    })?,
                )
                .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
                control_revision: u64::try_from(control_revision)
                    .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
                expires_at,
            }))
        })
    }
}

pub(crate) fn current_human_control_revision(
    transaction: &Transaction<'_>,
    project: ProjectId,
    seat: SeatId,
) -> Result<u64, StoreError> {
    let revision: Option<i64> = transaction
        .query_row(
            "SELECT control_revision FROM human_control_state WHERE project_id=?1 AND seat_id=?2",
            params![project.to_string(), seat.to_string()],
            |row| row.get(0),
        )
        .optional()?;
    revision
        .map(|value| {
            u64::try_from(value)
                .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))
        })
        .transpose()
        .map(|revision| revision.unwrap_or(0))
}

pub(crate) fn ensure_no_project_human_control(
    transaction: &Transaction<'_>,
    project: ProjectId,
    now: Timestamp,
) -> Result<(), StoreError> {
    let active: bool = transaction.query_row(
        "SELECT EXISTS(SELECT 1 FROM human_control_state WHERE project_id=?1 AND expires_at>?2)",
        params![project.to_string(), now.as_utc().to_rfc3339()],
        |row| row.get(0),
    )?;
    if active {
        Err(StoreError::HumanControlActive)
    } else {
        Ok(())
    }
}
