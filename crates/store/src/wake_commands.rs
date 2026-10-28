use super::{
    CommandId, CommitReceipt, OwnerLease, ProjectId, ProjectOperationRef, Store, StoreError,
    TaskId, Timestamp, WakeId, parse_id, payload_hash, replay_receipt, save_receipt,
};
use rusqlite::{OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WakeFailure {
    Transient,
    TargetUnavailable,
    StaleOwner,
    Cancelled,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WakeStopReason {
    AttemptsExhausted,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct WakeClaim {
    pub lease: OwnerLease,
    pub wake: WakeId,
    pub newly_claimed: bool,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub(crate) struct WakeClaimCommandReceipt {
    pub(crate) command_id: CommandId,
    pub(crate) claim: WakeClaim,
    pub(crate) commit: CommitReceipt,
}

impl Store {
    /// Atomically claims an eligible pending wake and acquires its target seat generation.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::RecoveryRequired`] or [`StoreError::InvalidOperationPermit`] when the
    /// operation capability is closed, stale, or scoped to another project. Returns
    /// [`StoreError::WakeNotEligible`] for an unavailable wake, [`StoreError::WakeAlreadyClaimed`]
    /// for an active claim, or a database/serialization error.
    #[allow(
        clippy::too_many_arguments,
        reason = "Keep the established wake-claim inputs together with the explicit project-operation capability."
    )]
    pub fn claim_wake(
        &self,
        command_id: CommandId,
        project: ProjectId,
        wake: WakeId,
        holder: &str,
        now: Timestamp,
        expires_at: Timestamp,
        operation: &ProjectOperationRef,
    ) -> Result<WakeClaim, StoreError> {
        let _operation_use = operation.enter(self, project)?;
        let payload_hash = payload_hash("claim_wake", &(project, wake, holder, now, expires_at))?;
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let wake_project: Option<String> = transaction
                .query_row(
                    "SELECT project_id FROM wake_intents WHERE id=?1",
                    [wake.to_string()],
                    |row| row.get(0),
                )
                .optional()?;
            let wake_project = wake_project.ok_or(StoreError::WakeNotEligible)?;
            if parse_id::<ProjectId>(&wake_project)? != project {
                return Err(StoreError::InvalidOperationPermit);
            }
            if let Some(receipt) =
                replay_receipt::<WakeClaimCommandReceipt>(&transaction, command_id, &payload_hash)?
            {
                return Ok(receipt.claim);
            }
            let claim = super::wake_claim::claim_in_transaction(
                &transaction,
                &super::wake_claim::ClaimRequest {
                    command_id,
                    project,
                    wake,
                    holder,
                    now,
                    expires_at,
                    payload_hash: &payload_hash,
                },
            )?;
            transaction.commit()?;
            Ok(claim)
        })
    }

    /// Records a failed wake delivery while keeping the wake pending for retry.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::RecoveryRequired`] or [`StoreError::InvalidOperationPermit`] for an
    /// unavailable or incorrectly scoped operation permit. Returns
    /// [`StoreError::WakeNotEligible`] for a missing/terminal wake,
    /// [`StoreError::RevisionConflict`] for a stale retry revision, or a database error.
    #[allow(
        clippy::too_many_arguments,
        reason = "Keep the established wake-retry inputs together with the explicit project-operation capability."
    )]
    pub fn defer_wake(
        &self,
        command_id: CommandId,
        project: ProjectId,
        wake: WakeId,
        expected_revision: u64,
        next_attempt_at: Timestamp,
        failure: WakeFailure,
        operation: &ProjectOperationRef,
    ) -> Result<CommitReceipt, StoreError> {
        let _operation_use = operation.enter(self, project)?;
        let payload_hash = payload_hash(
            "defer_wake",
            &(project, wake, expected_revision, next_attempt_at, failure),
        )?;
        self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let wake_project: Option<String> = transaction
                .query_row(
                    "SELECT project_id FROM wake_intents WHERE id=?1",
                    [wake.to_string()],
                    |row| row.get(0),
                )
                .optional()?;
            let wake_project = wake_project.ok_or(StoreError::WakeNotEligible)?;
            if parse_id::<ProjectId>(&wake_project)? != project {
                return Err(StoreError::InvalidOperationPermit);
            }
            if let Some(receipt) = replay_receipt(&transaction, command_id, &payload_hash)? {
                return Ok(receipt);
            }
            let row: Option<(String, i64)> = transaction
                .query_row(
                    "SELECT task_id,revision FROM wake_intents WHERE id=?1 AND project_id=?2 AND state='pending' AND stop_reason IS NULL",
                    params![wake.to_string(), project.to_string()],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?;
            let Some((task, stored_revision)) = row else {
                return Err(StoreError::WakeNotEligible);
            };
            let task = parse_id::<TaskId>(&task)?;
            if u64::try_from(stored_revision)
                .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?
                != expected_revision
            {
                return Err(StoreError::RevisionConflict);
            }
            let next_revision = expected_revision
                .checked_add(1)
                .ok_or(StoreError::MalformedRecord)?;
            let changed = transaction.execute(
                "UPDATE wake_intents SET attempts=attempts+1,next_attempt_at=?3,last_failure=?4,revision=?5
                 WHERE id=?1 AND project_id=?2 AND state='pending' AND stop_reason IS NULL AND revision=?6",
                params![
                    wake.to_string(),
                    project.to_string(),
                    next_attempt_at.as_utc().to_rfc3339(),
                    wake_failure_text(failure),
                    i64::try_from(next_revision).map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
                    i64::try_from(expected_revision).map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
                ],
            )?;
            if changed != 1 {
                return Err(StoreError::RevisionConflict);
            }
            let receipt = CommitReceipt {
                command_id,
                first_cursor: None,
                last_cursor: None,
                task: Some(task),
                queue_item: None,
            };
            save_receipt(&transaction, &payload_hash, &receipt)?;
            transaction.commit()?;
            Ok(receipt)
        })
    }

    /// Permanently stops a pending wake after retry exhaustion without deleting its history.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::RecoveryRequired`] or [`StoreError::InvalidOperationPermit`] for an
    /// unavailable or incorrectly scoped operation permit. Returns
    /// [`StoreError::RevisionConflict`] for a stale wake revision,
    /// [`StoreError::WakeNotEligible`] for a missing or non-pending wake, or a database/record error.
    #[allow(
        clippy::too_many_arguments,
        reason = "Keep the established wake-stop inputs together with the explicit project-operation capability."
    )]
    pub fn stop_wake(
        &self,
        command_id: CommandId,
        project: ProjectId,
        wake: WakeId,
        expected_revision: u64,
        reason: WakeStopReason,
        operation: &ProjectOperationRef,
    ) -> Result<CommitReceipt, StoreError> {
        let _operation_use = operation.enter(self, project)?;
        let payload_hash = payload_hash("stop_wake", &(project, wake, expected_revision, reason))?;
        self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let wake_project: Option<String> = transaction
                .query_row(
                    "SELECT project_id FROM wake_intents WHERE id=?1",
                    [wake.to_string()],
                    |row| row.get(0),
                )
                .optional()?;
            let wake_project = wake_project.ok_or(StoreError::WakeNotEligible)?;
            if parse_id::<ProjectId>(&wake_project)? != project {
                return Err(StoreError::InvalidOperationPermit);
            }
            if let Some(receipt) = replay_receipt(&transaction, command_id, &payload_hash)? {
                return Ok(receipt);
            }
            let row: Option<(String, i64, String, Option<String>)> = transaction
                .query_row(
                    "SELECT task_id,revision,state,stop_reason FROM wake_intents WHERE id=?1 AND project_id=?2",
                    params![wake.to_string(), project.to_string()],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
                )
                .optional()?;
            let Some((task, stored_revision, state, stop_reason)) = row else {
                return Err(StoreError::WakeNotEligible);
            };
            if u64::try_from(stored_revision)
                .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?
                != expected_revision
            {
                return Err(StoreError::RevisionConflict);
            }
            if state != "pending" || stop_reason.is_some() {
                return Err(StoreError::WakeNotEligible);
            }
            let next_revision = expected_revision
                .checked_add(1)
                .ok_or(StoreError::MalformedRecord)?;
            let changed = transaction.execute(
                "UPDATE wake_intents SET stop_reason=?3,revision=?4
                 WHERE id=?1 AND project_id=?2 AND state='pending' AND stop_reason IS NULL AND revision=?5",
                params![
                    wake.to_string(),
                    project.to_string(),
                    wake_stop_reason_text(reason),
                    i64::try_from(next_revision).map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
                    i64::try_from(expected_revision).map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
                ],
            )?;
            if changed != 1 {
                return Err(StoreError::RevisionConflict);
            }
            let receipt = CommitReceipt {
                command_id,
                first_cursor: None,
                last_cursor: None,
                task: Some(parse_id(&task)?),
                queue_item: None,
            };
            save_receipt(&transaction, &payload_hash, &receipt)?;
            transaction.commit()?;
            Ok(receipt)
        })
    }

    /// Marks a pending wake as delivered after the external notification succeeds.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::RecoveryRequired`] or [`StoreError::InvalidOperationPermit`] for an
    /// unavailable or incorrectly scoped operation permit, or an error if the wake is not pending
    /// or the database is unavailable.
    pub fn mark_wake_delivered(
        &self,
        wake: WakeId,
        operation: &ProjectOperationRef,
    ) -> Result<(), StoreError> {
        let project = operation.project();
        let _operation_use = operation.enter(self, project)?;
        self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let project: String = transaction.query_row(
                "SELECT project_id FROM wake_intents WHERE id=?1 AND state='pending' AND stop_reason IS NULL",
                [wake.to_string()],
                |row| row.get(0),
            )?;
            let project = parse_id::<ProjectId>(&project)?;
            if project != operation.project() {
                return Err(StoreError::InvalidOperationPermit);
            }
            let changed = transaction.execute("UPDATE wake_intents SET state='delivered', attempts=attempts+1 WHERE id=?1 AND state='pending' AND stop_reason IS NULL", [wake.to_string()])?;
            if changed != 1 {
                return Err(StoreError::MalformedRecord);
            }
            super::routine::occurrence_delivered(&transaction, project, wake, Timestamp::now())?;
            transaction.commit()?;
            Ok(())
        })
    }
}

pub(super) fn wake_stop_reason_text(reason: WakeStopReason) -> &'static str {
    match reason {
        WakeStopReason::AttemptsExhausted => "attempts_exhausted",
    }
}

pub(super) fn parse_wake_stop_reason(value: &str) -> Result<WakeStopReason, StoreError> {
    match value {
        "attempts_exhausted" => Ok(WakeStopReason::AttemptsExhausted),
        _ => Err(StoreError::MalformedRecord),
    }
}

pub(super) fn wake_failure_text(failure: WakeFailure) -> &'static str {
    match failure {
        WakeFailure::Transient => "transient",
        WakeFailure::TargetUnavailable => "target_unavailable",
        WakeFailure::StaleOwner => "stale_owner",
        WakeFailure::Cancelled => "cancelled",
    }
}

pub(super) fn parse_wake_failure(value: &str) -> Result<WakeFailure, StoreError> {
    match value {
        "transient" => Ok(WakeFailure::Transient),
        "target_unavailable" => Ok(WakeFailure::TargetUnavailable),
        "stale_owner" => Ok(WakeFailure::StaleOwner),
        "cancelled" => Ok(WakeFailure::Cancelled),
        _ => Err(StoreError::MalformedRecord),
    }
}
