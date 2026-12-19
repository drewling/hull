use super::{ProjectId, RunId, SeatId, Store, StoreError, TaskId, Timestamp, WakeId, parse_id};
pub use hull_core::{WakeFailure, WakeStopReason};
use rusqlite::{OptionalExtension, TransactionBehavior, params};

impl Store {
    /// Stops a reserved shell-completion wake whose worker can no longer deliver a result.
    /// This is idempotent because cancellation and shutdown may observe the same worker.
    pub fn stop_shell_completion_wake(&self, shell_task: &str) -> Result<(), StoreError> {
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            stop_shell_completion_wake(&transaction, Some(shell_task))?;
            transaction.commit()?;
            Ok(())
        })
    }

    /// Stops automatic delivery retries without closing the source task, so a later user action
    /// can persist the retained completion and resume the same request.
    pub fn abandon_shell_completion_wake(&self, shell_task: &str) -> Result<(), StoreError> {
        self.with_connection(|connection| {
            connection.execute(
                "UPDATE wake_intents SET stop_reason='source_interrupted',revision=revision+1
                 WHERE shell_task_id=?1 AND continuation_context IS NULL
                   AND state='pending' AND stop_reason IS NULL",
                [shell_task],
            )?;
            Ok(())
        })
    }

    /// Stops unfilled shell reservations, which belong to workers that cannot survive restart.
    pub fn stop_unfinished_shell_completion_wakes(&self) -> Result<(), StoreError> {
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            stop_shell_completion_wake(&transaction, None)?;
            transaction.commit()?;
            Ok(())
        })
    }

    /// Reserves a shell wake before its command starts, keeping the source task eligible until
    /// the terminal result is recorded. It is deliberately not due while the command runs.
    pub fn reserve_shell_completion_wake(
        &self,
        project: Option<ProjectId>,
        task: Option<TaskId>,
        seat: SeatId,
        source_run: RunId,
        shell_task: &str,
    ) -> Result<(), StoreError> {
        self.with_connection(|connection| {
            connection.execute(
                "INSERT INTO wake_intents(id,project_id,task_id,target_seat,source_run_id,state,shell_task_id)
                 VALUES(?1,?2,?3,?4,?5,'pending',?6)",
                params![WakeId::new().to_string(), project.map(|id| id.to_string()), task.map(|id| id.to_string()), seat.to_string(), source_run.to_string(), shell_task],
            )?;
            Ok(())
        })
    }

    /// Persists one finished background command as an idempotent durable wake.
    ///
    /// The command has already run. A conflict means a previous attempt saved this exact
    /// completion, so callers can acknowledge their in-memory claim without ever rerunning it.
    pub fn create_shell_completion_wake(
        &self,
        project: Option<ProjectId>,
        task: Option<TaskId>,
        seat: SeatId,
        source_run: RunId,
        shell_task: &str,
        continuation_context: &str,
    ) -> Result<(), StoreError> {
        self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            transaction.execute(
                "INSERT INTO wake_intents(id,project_id,task_id,target_seat,source_run_id,state,continuation_context,shell_task_id)
                 VALUES(?1,?2,?3,?4,?5,'pending',?6,?7)
                 ON CONFLICT(shell_task_id) DO UPDATE SET continuation_context=excluded.continuation_context,next_attempt_at=NULL,stop_reason=NULL
                 WHERE wake_intents.state='pending' AND (wake_intents.stop_reason IS NULL
                    OR (wake_intents.stop_reason='source_interrupted' AND wake_intents.continuation_context IS NULL))",
                params![
                    WakeId::new().to_string(),
                    project.map(|id| id.to_string()),
                    task.map(|id| id.to_string()),
                    seat.to_string(),
                    source_run.to_string(),
                    continuation_context,
                    shell_task,
                ],
            )?;
            transaction.commit()?;
            Ok(())
        })
    }

    /// Persists one request's completed shell commands as one continuation and retires the
    /// sibling reservations atomically.
    pub fn create_shell_completion_wake_batch(
        &self,
        project: Option<ProjectId>,
        task: Option<TaskId>,
        seat: SeatId,
        source_run: RunId,
        shell_tasks: &[String],
        continuation_context: &str,
    ) -> Result<(), StoreError> {
        let Some(primary) = shell_tasks.first() else {
            return Ok(());
        };
        self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            transaction.execute(
                "INSERT INTO wake_intents(id,project_id,task_id,target_seat,source_run_id,state,continuation_context,shell_task_id)
                 VALUES(?1,?2,?3,?4,?5,'pending',?6,?7)
                 ON CONFLICT(shell_task_id) DO UPDATE SET continuation_context=excluded.continuation_context,next_attempt_at=NULL,stop_reason=NULL
                 WHERE wake_intents.state='pending' AND (wake_intents.stop_reason IS NULL
                    OR (wake_intents.stop_reason='source_interrupted' AND wake_intents.continuation_context IS NULL))",
                params![WakeId::new().to_string(), project.map(|id| id.to_string()), task.map(|id| id.to_string()), seat.to_string(), source_run.to_string(), continuation_context, primary],
            )?;
            for sibling in &shell_tasks[1..] {
                transaction.execute(
                    "UPDATE wake_intents SET stop_reason='source_interrupted',revision=revision+1
                     WHERE shell_task_id=?1 AND state='pending' AND stop_reason IS NULL",
                    [sibling],
                )?;
            }
            transaction.commit()?;
            Ok(())
        })
    }

    /// Records a failed wake delivery while keeping the wake pending for retry.
    ///
    /// # Errors
    ///
    /// Returns [`crate::RunErrorKind::WakeNotEligible`] for a missing or terminal wake,
    /// [`crate::CommandErrorKind::RevisionConflict`] for a stale retry revision, or a database error.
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
            let row = transaction
                .query_row(
                    "SELECT project_id,target_seat,revision,state,stop_reason FROM wake_intents WHERE id=?1",
                    [wake.to_string()],
                    |row| Ok((row.get::<_, Option<String>>(0)?, row.get::<_, String>(1)?, row.get::<_, i64>(2)?, row.get::<_, String>(3)?, row.get::<_, Option<String>>(4)?)),
                )
                .optional()?;
            let Some((wake_project, target_seat, stored_revision, state, stop_reason)) = row else {
                return Err(StoreError::Run(crate::RunErrorKind::WakeNotEligible));
            };
            if wake_project.as_deref().map(parse_id::<ProjectId>).transpose()? != project {
                return Err(StoreError::Project(crate::ProjectErrorKind::NotFound));
            }
            if state != "pending" || stop_reason.is_some() {
                return Err(StoreError::Run(crate::RunErrorKind::WakeNotEligible));
            }
            if parse_id::<SeatId>(&target_seat)? != seat {
                return Err(StoreError::Work(crate::WorkErrorKind::WrongOwner));
            }
            if u64::try_from(stored_revision)
                .map_err(|source| StoreError::caused(StoreError::Persistence(crate::PersistenceError::MalformedRecord), source))?
                != expected_revision
            {
                return Err(StoreError::Command(crate::CommandErrorKind::RevisionConflict));
            }
            let next_revision = expected_revision
                .checked_add(1)
                .ok_or(StoreError::Persistence(crate::PersistenceError::MalformedRecord))?;
            transaction.execute(
                "UPDATE wake_intents SET attempts=attempts+1,next_attempt_at=?2,last_failure=?3,revision=?4 WHERE id=?1",
                params![
                    wake.to_string(),
                    next_attempt_at.to_string(),
                    wake_failure_text(failure),
                    i64::try_from(next_revision).map_err(|source| StoreError::caused(StoreError::Persistence(crate::PersistenceError::MalformedRecord), source))?,
                ],
            )?;
            transaction.commit()?;
            Ok(())
        })
    }

    /// Permanently stops a pending wake after retry exhaustion without deleting its history.
    ///
    /// # Errors
    ///
    /// Returns [`crate::CommandErrorKind::RevisionConflict`] for a stale wake revision,
    /// [`crate::RunErrorKind::WakeNotEligible`] for a missing or non-pending wake, or a database/record error.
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
            return Err(StoreError::Run(crate::RunErrorKind::WakeNotEligible));
        }
        self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let row = transaction
                .query_row(
                    "SELECT project_id,target_seat,revision,state,stop_reason FROM wake_intents WHERE id=?1",
                    [wake.to_string()],
                    |row| Ok((row.get::<_, Option<String>>(0)?, row.get::<_, String>(1)?, row.get::<_, i64>(2)?, row.get::<_, String>(3)?, row.get::<_, Option<String>>(4)?)),
                )
                .optional()?;
            let Some((wake_project, target_seat, stored_revision, state, stop_reason)) = row else {
                return Err(StoreError::Run(crate::RunErrorKind::WakeNotEligible));
            };
            if wake_project.as_deref().map(parse_id::<ProjectId>).transpose()? != project {
                return Err(StoreError::Project(crate::ProjectErrorKind::NotFound));
            }
            if parse_id::<SeatId>(&target_seat)? != seat {
                return Err(StoreError::Work(crate::WorkErrorKind::WrongOwner));
            }
            if u64::try_from(stored_revision)
                .map_err(|source| StoreError::caused(StoreError::Persistence(crate::PersistenceError::MalformedRecord), source))?
                != expected_revision
            {
                return Err(StoreError::Command(crate::CommandErrorKind::RevisionConflict));
            }
            if state != "pending" || stop_reason.is_some() {
                return Err(StoreError::Run(crate::RunErrorKind::WakeNotEligible));
            }
            let next_revision = expected_revision
                .checked_add(1)
                .ok_or(StoreError::Persistence(crate::PersistenceError::MalformedRecord))?;
            transaction.execute(
                "UPDATE wake_intents SET stop_reason=?2,revision=?3 WHERE id=?1",
                params![
                    wake.to_string(),
                    wake_stop_reason_text(reason),
                    i64::try_from(next_revision).map_err(|source| StoreError::caused(StoreError::Persistence(crate::PersistenceError::MalformedRecord), source))?,
                ],
            )?;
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
            hull_core::WakeTarget::Project { .. } => {
                return Err(StoreError::Run(crate::RunErrorKind::WakeNotEligible));
            }
        };
        let shell_completion = wake
            .continuation_context
            .as_deref()
            .and_then(|context| serde_json::from_str::<serde_json::Value>(context).ok())
            .is_some_and(|context| context["kind"] == "shell_completion");
        if wake.decision.is_none() && !shell_completion {
            return Err(StoreError::Run(crate::RunErrorKind::WakeNotEligible));
        }
        let revision = i64::try_from(wake.revision).map_err(|source| {
            StoreError::caused(
                StoreError::Persistence(crate::PersistenceError::MalformedRecord),
                source,
            )
        })?;
        self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let changed = transaction.execute(
                "UPDATE wake_intents SET stop_reason='source_interrupted', revision=revision+1
                 WHERE id=?1 AND project_id IS ?2 AND target_seat=?3 AND source_run_id=?4
                   AND ((decision_id=?5) OR (?6=1 AND decision_id IS NULL AND shell_task_id IS NOT NULL))
                   AND revision=?7 AND state='pending' AND stop_reason IS NULL
                   AND task_id IS NULL AND EXISTS(SELECT 1 FROM runs r
                       WHERE r.id=wake_intents.source_run_id AND r.project_id IS wake_intents.project_id AND r.seat_id=wake_intents.target_seat
                         AND r.source_task_id IS NULL AND r.state IN ('interrupted','failed','cancelled'))",
                params![wake.id.to_string(), project.map(|id| id.to_string()), seat.to_string(), source_run.to_string(), wake.decision.map(|id| id.to_string()), if shell_completion { 1 } else { 0 }, revision],
            )?;
            if changed != 1 {
                return Err(StoreError::Run(crate::RunErrorKind::WakeNotEligible));
            }
            transaction.commit()?;
            Ok(())
        })
    }
}

pub(crate) fn stop_shell_completion_wake(
    transaction: &rusqlite::Transaction<'_>,
    shell_task: Option<&str>,
) -> Result<(), StoreError> {
    let tasks = {
        let mut statement = transaction.prepare(
            "SELECT task_id FROM wake_intents WHERE shell_task_id IS NOT NULL
             AND continuation_context IS NULL AND state='pending'
             AND (?1 IS NULL OR shell_task_id=?1)",
        )?;
        statement
            .query_map([shell_task], |row| row.get::<_, Option<String>>(0))?
            .collect::<Result<Vec<_>, _>>()?
    };
    transaction.execute(
        "UPDATE wake_intents SET stop_reason='source_interrupted',revision=revision+1
         WHERE shell_task_id IS NOT NULL AND continuation_context IS NULL
           AND state='pending' AND stop_reason IS NULL
           AND (?1 IS NULL OR shell_task_id=?1)",
        [shell_task],
    )?;
    for task in tasks.into_iter().flatten() {
        crate::runs::close_ended_task(transaction, parse_id::<TaskId>(&task)?)?;
    }
    Ok(())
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
        _ => Err(StoreError::Persistence(
            crate::PersistenceError::MalformedRecord,
        )),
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
        _ => Err(StoreError::Persistence(
            crate::PersistenceError::MalformedRecord,
        )),
    }
}
