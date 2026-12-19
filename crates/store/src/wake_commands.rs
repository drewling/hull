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
    ) -> Result<Vec<String>, StoreError> {
        if shell_tasks.is_empty() {
            return Ok(Vec::new());
        }
        self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let mut active_tasks = Vec::new();
            for shell_task in shell_tasks {
                let active = transaction.query_row(
                    "SELECT EXISTS(SELECT 1 FROM wake_intents WHERE shell_task_id=?1 AND state='pending' AND stop_reason IS NULL)",
                    [shell_task],
                    |row| row.get::<_, bool>(0),
                )?;
                if active {
                    active_tasks.push(shell_task);
                }
            }
            if active_tasks.is_empty() {
                transaction.commit()?;
                return Ok(Vec::new());
            }
            let mut continuation: serde_json::Value = serde_json::from_str(continuation_context)?;
            if let Some(results) = continuation
                .get_mut("results")
                .and_then(serde_json::Value::as_array_mut)
            {
                results.retain(|result| {
                        result
                            .get("result")
                            .and_then(|result| result.get("task_id"))
                        .and_then(serde_json::Value::as_str)
                        .is_some_and(|id| active_tasks.iter().any(|task| *task == id))
                });
            }
            let continuation_context = serde_json::to_string(&continuation)?;
            // Workers persist as they exit, including while their source run is still active.
            // Keep one continuation per source run so those early writes retain the old
            // one-message batching behavior when the run eventually releases its seat.
            let existing = transaction
                .query_row(
                    "SELECT id,continuation_context FROM wake_intents
                     WHERE project_id IS ?1 AND target_seat=?2 AND source_run_id=?3
                       AND state='pending' AND stop_reason IS NULL
                       AND continuation_context IS NOT NULL AND shell_task_id IS NOT NULL
                     ORDER BY rowid LIMIT 1",
                    params![project.map(|id| id.to_string()), seat.to_string(), source_run.to_string()],
                    |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
                )
                .optional()?;
            if let Some((wake, previous)) = existing {
                let mut previous: serde_json::Value = serde_json::from_str(&previous)?;
                let next: serde_json::Value = serde_json::from_str(&continuation_context)?;
                if let (Some(previous), Some(next)) = (
                    previous.get_mut("results").and_then(serde_json::Value::as_array_mut),
                    next.get("results").and_then(serde_json::Value::as_array),
                ) {
                    previous.extend(next.iter().cloned());
                }
                transaction.execute(
                    "UPDATE wake_intents SET continuation_context=?2,next_attempt_at=NULL WHERE id=?1",
                    params![wake, serde_json::to_string(&previous)?],
                )?;
                for shell_task in &active_tasks {
                    transaction.execute(
                        "UPDATE wake_intents SET stop_reason='source_interrupted',revision=revision+1
                         WHERE shell_task_id=?1 AND id!=?2 AND state='pending' AND stop_reason IS NULL",
                        params![shell_task, wake],
                    )?;
                }
                transaction.commit()?;
                return Ok(active_tasks.into_iter().cloned().collect());
            }
            let primary = active_tasks[0];
            transaction.execute(
                "INSERT INTO wake_intents(id,project_id,task_id,target_seat,source_run_id,state,continuation_context,shell_task_id)
                 VALUES(?1,?2,?3,?4,?5,'pending',?6,?7)
                 ON CONFLICT(shell_task_id) DO UPDATE SET continuation_context=excluded.continuation_context,next_attempt_at=NULL
                 WHERE wake_intents.state='pending' AND wake_intents.stop_reason IS NULL",
                params![WakeId::new().to_string(), project.map(|id| id.to_string()), task.map(|id| id.to_string()), seat.to_string(), source_run.to_string(), continuation_context, primary],
            )?;
            for sibling in &active_tasks[1..] {
                transaction.execute(
                    "UPDATE wake_intents SET stop_reason='source_interrupted',revision=revision+1
                     WHERE shell_task_id=?1 AND state='pending' AND stop_reason IS NULL",
                    [sibling],
                )?;
            }
            transaction.commit()?;
            Ok(active_tasks.into_iter().cloned().collect())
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
        failure: WakeFailure,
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
                "UPDATE wake_intents SET stop_reason=?2,last_failure=?3,revision=?4 WHERE id=?1",
                params![
                    wake.to_string(),
                    wake_stop_reason_text(reason),
                    wake_failure_text(failure),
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
                   AND (decision_id=?5 OR (decision_id IS NULL AND shell_task_id IS NOT NULL))
                   AND revision=?6 AND state='pending' AND stop_reason IS NULL
                   AND task_id IS NULL AND EXISTS(SELECT 1 FROM runs r
                       WHERE r.id=wake_intents.source_run_id AND r.project_id IS wake_intents.project_id AND r.seat_id=wake_intents.target_seat
                         AND r.source_task_id IS NULL AND r.state IN ('interrupted','failed','cancelled'))",
                params![wake.id.to_string(), project.map(|id| id.to_string()), seat.to_string(), source_run.to_string(), wake.decision.map(|id| id.to_string()), revision],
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
    if let Some(shell_task) = shell_task {
        let identity = transaction
            .query_row(
                "SELECT project_id,source_run_id FROM wake_intents WHERE shell_task_id=?1 ORDER BY rowid LIMIT 1",
                [shell_task],
                |row| Ok((row.get::<_, Option<String>>(0)?, row.get::<_, String>(1)?)),
            )
            .optional()?;
        let aggregate = identity.and_then(|(project, source_run)| {
            let mut statement = transaction.prepare(
                "SELECT id,continuation_context FROM wake_intents WHERE project_id IS ?1 AND source_run_id=?2 AND state='pending' AND stop_reason IS NULL AND continuation_context IS NOT NULL ORDER BY rowid",
            ).ok()?;
            statement.query_map(params![project, source_run], |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))).ok()?
                .filter_map(Result::ok)
                .find(|(_, context)| serde_json::from_str::<serde_json::Value>(context).ok().and_then(|context| context.get("results")?.as_array().map(|results| results.iter().any(|result| result.get("result").and_then(|result| result.get("task_id")).and_then(serde_json::Value::as_str) == Some(shell_task)))).unwrap_or(false))
        });
        if let Some((aggregate, context)) = aggregate {
            let mut context: serde_json::Value = serde_json::from_str(&context)?;
            let mut results = context
                .get_mut("results")
                .and_then(serde_json::Value::as_array_mut);
            if let Some(results) = results.as_deref_mut() {
                results.retain(|result| {
                    result
                        .get("result")
                        .and_then(|result| result.get("task_id"))
                        .and_then(serde_json::Value::as_str)
                        != Some(shell_task)
                });
            }
            let empty = results.as_ref().is_none_or(|results| results.is_empty());
            if empty {
                transaction.execute(
                    "UPDATE wake_intents SET stop_reason='source_interrupted',revision=revision+1 WHERE id=?1",
                    [&aggregate],
                )?;
            } else {
                transaction.execute(
                    "UPDATE wake_intents SET continuation_context=?2 WHERE id=?1",
                    params![aggregate, serde_json::to_string(&context)?],
                )?;
            }
            transaction.execute(
                "UPDATE wake_intents SET stop_reason='source_interrupted',revision=revision+1
                 WHERE shell_task_id=?1 AND id!=?2 AND state='pending' AND stop_reason IS NULL",
                params![shell_task, aggregate],
            )?;
            return Ok(());
        }
    }
    let tasks = {
        let mut statement = transaction.prepare(
            "SELECT task_id FROM wake_intents WHERE shell_task_id IS NOT NULL
             AND state='pending' AND (shell_task_id=?1 OR (?1 IS NULL AND continuation_context IS NULL))",
        )?;
        statement
            .query_map([shell_task], |row| row.get::<_, Option<String>>(0))?
            .collect::<Result<Vec<_>, _>>()?
    };
    transaction.execute(
        "UPDATE wake_intents SET stop_reason='source_interrupted',revision=revision+1
         WHERE shell_task_id IS NOT NULL
           AND state='pending' AND stop_reason IS NULL
           AND (shell_task_id=?1 OR (?1 IS NULL AND continuation_context IS NULL))",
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
        WakeStopReason::Cancelled => "cancelled",
        WakeStopReason::SourceInterrupted => "source_interrupted",
    }
}

pub(super) fn parse_wake_stop_reason(value: &str) -> Result<WakeStopReason, StoreError> {
    match value {
        "attempts_exhausted" => Ok(WakeStopReason::AttemptsExhausted),
        "cancelled" => Ok(WakeStopReason::Cancelled),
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::NewRun;
    use hull_core::{RunState, RunTarget, Timestamp};

    fn shell_context(id: &str) -> String {
        format!(r#"{{"kind":"shell_completion","results":[{{"result":{{"task_id":"{id}"}}}}]}}"#)
    }

    fn persisted_host_run(store: &Store) -> RunId {
        let run = RunId::new();
        store
            .begin_run(&NewRun {
                id: run,
                target: RunTarget::Host,
                seat: SeatId::HULL_LEAD,
                route_id: "test".into(),
                model: "test".into(),
            })
            .unwrap();
        run
    }

    #[test]
    fn aggregate_retains_unread_results_and_retires_sibling_reservations() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(directory.path().join("hull.sqlite")).unwrap();
        let run = persisted_host_run(&store);
        for task in ["a", "b"] {
            store
                .reserve_shell_completion_wake(None, None, SeatId::HULL_LEAD, run, task)
                .unwrap();
            store
                .create_shell_completion_wake_batch(
                    None,
                    None,
                    SeatId::HULL_LEAD,
                    run,
                    &[task.into()],
                    &shell_context(task),
                )
                .unwrap();
        }
        let connection = rusqlite::Connection::open(directory.path().join("hull.sqlite")).unwrap();
        let live: i64 = connection.query_row("SELECT COUNT(*) FROM wake_intents WHERE source_run_id=?1 AND state='pending' AND stop_reason IS NULL", [run.to_string()], |row| row.get(0)).unwrap();
        assert_eq!(live, 1);
        store.stop_shell_completion_wake("b").unwrap();
        let context: String = connection.query_row("SELECT continuation_context FROM wake_intents WHERE source_run_id=?1 AND state='pending' AND stop_reason IS NULL", [run.to_string()], |row| row.get(0)).unwrap();
        assert!(context.contains("\"a\""));
        assert!(!context.contains("\"b\""));
        store.stop_shell_completion_wake("a").unwrap();
        let live: i64 = connection
            .query_row(
                "SELECT COUNT(*) FROM wake_intents WHERE source_run_id=?1 AND state='pending' AND stop_reason IS NULL",
                [run.to_string()],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(live, 0, "the retired sibling remains consumable by task id");
    }

    #[test]
    fn cancelled_reservation_is_not_appended_to_an_aggregate() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(directory.path().join("hull.sqlite")).unwrap();
        let run = persisted_host_run(&store);
        store
            .reserve_shell_completion_wake(None, None, SeatId::HULL_LEAD, run, "a")
            .unwrap();
        store
            .create_shell_completion_wake_batch(
                None,
                None,
                SeatId::HULL_LEAD,
                run,
                &["a".into()],
                &shell_context("a"),
            )
            .unwrap();
        store
            .reserve_shell_completion_wake(None, None, SeatId::HULL_LEAD, run, "b")
            .unwrap();
        store.stop_shell_completion_wake("b").unwrap();
        let retained = store
            .create_shell_completion_wake_batch(
                None,
                None,
                SeatId::HULL_LEAD,
                run,
                &["b".into()],
                &shell_context("b"),
            )
            .unwrap();
        assert!(
            retained.is_empty(),
            "a stopped reservation cannot create a continuation"
        );
        let connection = rusqlite::Connection::open(directory.path().join("hull.sqlite")).unwrap();
        let context: String = connection.query_row("SELECT continuation_context FROM wake_intents WHERE source_run_id=?1 AND state='pending' AND stop_reason IS NULL", [run.to_string()], |row| row.get(0)).unwrap();
        assert!(context.contains("\"a\""));
        assert!(!context.contains("\"b\""));
        store
            .finish_run(run, RunState::Cancelled, SeatId::HULL_LEAD, None)
            .unwrap();
        let live: i64 = connection
            .query_row(
                "SELECT COUNT(*) FROM wake_intents WHERE source_run_id=?1 AND state='pending' AND stop_reason IS NULL",
                [run.to_string()],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(live, 0, "a cancelled source stops its shell continuation");
    }

    #[test]
    fn mixed_batch_reports_only_reservations_that_remain_durable() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(directory.path().join("hull.sqlite")).unwrap();
        let run = persisted_host_run(&store);
        for task in ["a", "b"] {
            store
                .reserve_shell_completion_wake(None, None, SeatId::HULL_LEAD, run, task)
                .unwrap();
        }
        store.stop_shell_completion_wake("b").unwrap();
        let retained = store
            .create_shell_completion_wake_batch(
                None,
                None,
                SeatId::HULL_LEAD,
                run,
                &["a".into(), "b".into()],
                r#"{"kind":"shell_completion","results":[{"result":{"task_id":"a"}},{"result":{"task_id":"b"}}]}"#,
            )
            .unwrap();
        assert_eq!(retained, vec!["a"]);
    }

    #[test]
    fn shell_completion_from_a_failed_source_remains_due() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(directory.path().join("hull.sqlite")).unwrap();
        let run = persisted_host_run(&store);
        store
            .reserve_shell_completion_wake(None, None, SeatId::HULL_LEAD, run, "a")
            .unwrap();
        store
            .create_shell_completion_wake_batch(
                None,
                None,
                SeatId::HULL_LEAD,
                run,
                &["a".into()],
                &shell_context("a"),
            )
            .unwrap();
        store
            .finish_run(run, RunState::Failed, SeatId::HULL_LEAD, None)
            .unwrap();
        assert_eq!(
            store
                .pending_host_wakes_due_page(Timestamp::now(), None, 10)
                .unwrap()
                .wakes
                .len(),
            1
        );
    }

    #[test]
    fn a_late_completion_appends_without_retiring_a_still_running_sibling() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(directory.path().join("hull.sqlite")).unwrap();
        let run = persisted_host_run(&store);
        for task in ["a", "b", "c"] {
            store
                .reserve_shell_completion_wake(None, None, SeatId::HULL_LEAD, run, task)
                .unwrap();
        }
        for task in ["a", "c", "b"] {
            store
                .create_shell_completion_wake_batch(
                    None,
                    None,
                    SeatId::HULL_LEAD,
                    run,
                    &[task.into()],
                    &shell_context(task),
                )
                .unwrap();
        }
        let connection = rusqlite::Connection::open(directory.path().join("hull.sqlite")).unwrap();
        let context: String = connection
            .query_row(
                "SELECT continuation_context FROM wake_intents WHERE source_run_id=?1 AND state='pending' AND stop_reason IS NULL AND continuation_context IS NOT NULL",
                [run.to_string()],
                |row| row.get(0),
            )
            .unwrap();
        for task in ["a", "b", "c"] {
            assert!(context.contains(&format!("\"{task}\"")), "missing {task}");
        }
    }
}
