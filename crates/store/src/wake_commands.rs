use super::{ProjectId, SeatId, Store, StoreError, Timestamp, WakeId, parse_id};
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

pub use hull_core::WakeStopReason;

impl Store {
    /// Records a failed wake delivery while keeping the wake pending for retry.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::WakeNotEligible`] for a missing/terminal wake,
    /// [`StoreError::RevisionConflict`] for a stale retry revision, or a database error.
    #[expect(
        clippy::too_many_arguments,
        reason = "Deferral atomically validates wake ownership and revision before recording retry state."
    )]
    pub fn defer_wake(
        &self,
        project: Option<ProjectId>,
        wake: WakeId,
        seat: SeatId,
        expected_revision: u64,
        next_attempt_at: Timestamp,
        failure: WakeFailure,
    ) -> Result<(), StoreError> {
        self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let wake_project: Option<Option<String>> = transaction
                .query_row(
                    "SELECT project_id FROM wake_intents WHERE id=?1",
                    [wake.to_string()],
                    |row| row.get(0),
                )
                .optional()?;
            let wake_project = wake_project.ok_or(StoreError::WakeNotEligible)?;
            if wake_project.as_deref().map(parse_id::<ProjectId>).transpose()? != project {
                return Err(StoreError::ProjectNotFound);
            }
            let row: Option<(String, i64)> = transaction
                .query_row(
                    "SELECT target_seat,revision FROM wake_intents WHERE id=?1 AND project_id IS ?2 AND state='pending' AND stop_reason IS NULL",
                    params![wake.to_string(), project.map(|id| id.to_string())],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?;
            let Some((target_seat, stored_revision)) = row else {
                return Err(StoreError::WakeNotEligible);
            };
            if parse_id::<SeatId>(&target_seat)? != seat {
                return Err(StoreError::WrongOwner);
            }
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
                 WHERE id=?1 AND project_id IS ?2 AND state='pending' AND stop_reason IS NULL AND revision=?6",
                params![
                    wake.to_string(),
                    project.map(|id| id.to_string()),
                    next_attempt_at.to_string(),
                    wake_failure_text(failure),
                    i64::try_from(next_revision).map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
                    i64::try_from(expected_revision).map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
                ],
            )?;
            if changed != 1 {
                return Err(StoreError::RevisionConflict);
            }
            transaction.commit()?;
            Ok(())
        })
    }

    /// Permanently stops a pending wake after retry exhaustion without deleting its history.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::RevisionConflict`] for a stale wake revision,
    /// [`StoreError::WakeNotEligible`] for a missing or non-pending wake, or a database/record error.
    #[expect(
        clippy::too_many_arguments,
        reason = "Stopping atomically validates wake ownership and revision while preserving its history."
    )]
    pub fn stop_wake(
        &self,
        project: Option<ProjectId>,
        wake: WakeId,
        seat: SeatId,
        expected_revision: u64,
        reason: WakeStopReason,
    ) -> Result<(), StoreError> {
        if reason == WakeStopReason::SourceInterrupted {
            return Err(StoreError::WakeNotEligible);
        }
        self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let wake_project: Option<Option<String>> = transaction
                .query_row(
                    "SELECT project_id FROM wake_intents WHERE id=?1",
                    [wake.to_string()],
                    |row| row.get(0),
                )
                .optional()?;
            let wake_project = wake_project.ok_or(StoreError::WakeNotEligible)?;
            if wake_project.as_deref().map(parse_id::<ProjectId>).transpose()? != project {
                return Err(StoreError::ProjectNotFound);
            }
            let row: Option<(String, i64, String, Option<String>)> = transaction
                .query_row(
                    "SELECT target_seat,revision,state,stop_reason FROM wake_intents WHERE id=?1 AND project_id IS ?2",
                    params![wake.to_string(), project.map(|id| id.to_string())],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
                )
                .optional()?;
            let Some((target_seat, stored_revision, state, stop_reason)) = row else {
                return Err(StoreError::WakeNotEligible);
            };
            if parse_id::<SeatId>(&target_seat)? != seat {
                return Err(StoreError::WrongOwner);
            }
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
                 WHERE id=?1 AND project_id IS ?2 AND state='pending' AND stop_reason IS NULL AND revision=?5",
                params![
                    wake.to_string(),
                    project.map(|id| id.to_string()),
                    wake_stop_reason_text(reason),
                    i64::try_from(next_revision).map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
                    i64::try_from(expected_revision).map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
                ],
            )?;
            if changed != 1 {
                return Err(StoreError::RevisionConflict);
            }
            transaction.commit()?;
            Ok(())
        })
    }

    /// Stops an interrupted chat continuation only if its durable source still matches.
    ///
    /// # Errors
    /// Returns an error if the wake is stale, its source is not terminal, or persistence fails.
    pub fn stop_interrupted_chat_wake(&self, wake: &crate::WakeIntent) -> Result<(), StoreError> {
        let (project, source_run, seat) = match wake.target {
            hull_core::WakeTarget::ProjectChat {
                project,
                source_run,
                seat,
            } => (Some(project), source_run, seat),
            hull_core::WakeTarget::Host { source_run, seat } => (None, source_run, seat),
            hull_core::WakeTarget::Project { .. } => return Err(StoreError::WakeNotEligible),
        };
        let decision = wake.decision.ok_or(StoreError::WakeNotEligible)?;
        let revision = i64::try_from(wake.revision)
            .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?;
        self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let changed = transaction.execute(
                "UPDATE wake_intents SET stop_reason='source_interrupted', revision=revision+1
                 WHERE id=?1 AND project_id IS ?2 AND target_seat=?3 AND source_run_id=?4
                   AND decision_id=?5 AND revision=?6 AND state='pending' AND stop_reason IS NULL
                   AND task_id IS NULL AND EXISTS(SELECT 1 FROM runs r
                       WHERE r.id=wake_intents.source_run_id AND r.project_id IS wake_intents.project_id AND r.seat_id=wake_intents.target_seat
                         AND r.source_task_id IS NULL AND r.state IN ('interrupted','failed','cancelled'))",
                params![wake.id.to_string(), project.map(|id| id.to_string()), seat.to_string(), source_run.to_string(), decision.to_string(), revision],
            )?;
            if changed != 1 {
                return Err(StoreError::WakeNotEligible);
            }
            transaction.commit()?;
            Ok(())
        })
    }

    /// Marks a pending wake as delivered after the external notification succeeds.
    ///
    /// # Errors
    ///
    /// Returns an error if the wake is not pending
    /// or the database is unavailable.
    pub fn mark_wake_delivered(&self, project: ProjectId, wake: WakeId) -> Result<(), StoreError> {
        self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let stored_project: String = transaction.query_row(
                "SELECT project_id FROM wake_intents WHERE id=?1 AND state='pending' AND stop_reason IS NULL",
                [wake.to_string()],
                |row| row.get(0),
            )?;
            let stored_project = parse_id::<ProjectId>(&stored_project)?;
            if stored_project != project {
                return Err(StoreError::ProjectNotFound);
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
        WakeStopReason::SourceInterrupted => "source_interrupted",
    }
}

pub(super) fn parse_wake_stop_reason(value: &str) -> Result<WakeStopReason, StoreError> {
    match value {
        "attempts_exhausted" => Ok(WakeStopReason::AttemptsExhausted),
        "source_interrupted" => Ok(WakeStopReason::SourceInterrupted),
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
