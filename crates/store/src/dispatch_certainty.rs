use super::{
    Actor, AggregateId, AttemptId, CommandId, CommitReceipt, DomainEvent, OwnerFence, RunId, Store,
    StoreError, TransactionBehavior, append_event, load_run_context, next_aggregate_version,
    payload_hash, replay_receipt, save_receipt, validate_run_attempt_fence,
};
use rusqlite::params;

impl Store {
    /// Durably marks a provider invocation uncertain before Runtime calls the provider.
    ///
    /// Each provider invocation uses its own command ID. An exact replay returns the prior receipt;
    /// a distinct invocation can only preserve or increase the certainty marker.
    ///
    /// # Errors
    /// Returns an error if the owner fence is stale, the attempt is not running, or the transaction
    /// cannot be committed.
    pub fn mark_provider_dispatch_possible(
        &self,
        command_id: CommandId,
        run: RunId,
        attempt: AttemptId,
        fence: OwnerFence,
    ) -> Result<CommitReceipt, StoreError> {
        let input_hash = payload_hash("provider_dispatch_possible.v1", &(run, attempt, fence))?;
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some(receipt) = replay_receipt(&transaction, command_id, &input_hash)? {
                transaction.commit()?;
                return Ok(receipt);
            }
            validate_run_attempt_fence(&transaction, run, attempt, fence)?;
            let context = load_run_context(&transaction, run)?;
            let updated = transaction.execute(
                "UPDATE attempts SET provider_dispatch_certainty='may_have_dispatched'
                 WHERE run_id=?1 AND attempt_id=?2 AND state='running'",
                params![run.to_string(), attempt.to_string()],
            )?;
            if updated != 1 {
                return Err(StoreError::InvalidTransition);
            }
            let cursor = append_event(
                &transaction,
                &context.scope,
                AggregateId::Attempt(attempt),
                next_aggregate_version(&transaction, "attempt", &attempt.to_string())?,
                command_id,
                Actor::Seat(fence.seat),
                DomainEvent::ProviderInvocationMayHaveDispatched { run, attempt },
            )?;
            let receipt = CommitReceipt {
                command_id,
                first_cursor: Some(cursor),
                last_cursor: Some(cursor),
                task: Some(context.task),
                queue_item: None,
            };
            save_receipt(&transaction, &input_hash, &receipt)?;
            transaction.commit()?;
            Ok(receipt)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{CommandId, Store};
    use hull_core::{
        AttemptId, AttemptRouteSnapshot, ContentHash, OwnerFence, ProjectId, ProjectRelativePath,
        QueueItemId, RunContext, RunId, Scope, SeatId, SourceRevision, TaskId, Timestamp,
    };
    use rusqlite::params;
    use tempfile::TempDir;

    struct RunningRun {
        directory: TempDir,
        store: Store,
        run: RunId,
        attempt: AttemptId,
        fence: OwnerFence,
        route: AttemptRouteSnapshot,
        start_command: CommandId,
    }

    fn running_run(tracked: bool) -> RunningRun {
        let directory = TempDir::new().unwrap();
        let store = Store::open(directory.path().join("hull.sqlite3")).unwrap();
        let project = ProjectId::new();
        let seat = SeatId::new();
        let task = TaskId::new();
        store
            .create_project(CommandId::new(), project, "Blocked run safety")
            .unwrap();
        store
            .create_seat(
                CommandId::new(),
                project,
                seat,
                "Blocked run seat",
                "worker",
            )
            .unwrap();
        store
            .create_task(
                CommandId::new(),
                project,
                task,
                "Blocked run safety",
                QueueItemId::new(),
                seat,
            )
            .unwrap();
        let fence = store
            .acquire_owner(
                project,
                seat,
                "blocked-run-safety-test",
                Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(5)),
            )
            .unwrap()
            .fence;
        let source_revision = SourceRevision::new(
            ProjectRelativePath::new("instructions.md").unwrap(),
            ContentHash::sha256(b"instructions"),
        );
        let run = RunId::new();
        store
            .begin_run(
                CommandId::new(),
                RunContext::new(
                    run,
                    task,
                    Scope::new(project, None, None).unwrap(),
                    fence,
                    vec![source_revision.clone()],
                ),
            )
            .unwrap();
        let attempt = AttemptId::new();
        let route = AttemptRouteSnapshot {
            provider: "fixture".into(),
            route: "fixture-route".into(),
            model: "fixture-model".into(),
            source_revision,
            credential_ref: None,
        };
        let command_id = CommandId::new();
        if tracked {
            store
                .start_attempt_with_dispatch_tracking(
                    command_id,
                    run,
                    attempt,
                    route.clone(),
                    fence,
                )
                .unwrap();
        } else {
            store
                .start_attempt(command_id, run, attempt, route.clone(), fence)
                .unwrap();
        }
        RunningRun {
            directory,
            store,
            run,
            attempt,
            fence,
            route,
            start_command: command_id,
        }
    }

    fn certainty(running: &RunningRun) -> Option<String> {
        running
            .store
            .with_connection(|connection| {
                Ok(connection.query_row(
                    "SELECT provider_dispatch_certainty FROM attempts WHERE run_id=?1 AND attempt_id=?2",
                    params![running.run.to_string(), running.attempt.to_string()],
                    |row| row.get(0),
                )?)
            })
            .unwrap()
    }

    #[test]
    fn unknown_attempt_certainty_stays_unknown_after_reopen() {
        let running = running_run(false);
        let database = running.directory.path().join("hull.sqlite3");
        let RunningRun {
            directory: _directory,
            store,
            run,
            attempt,
            ..
        } = running;
        drop(store);

        let store = Store::open(&database).unwrap();
        store
            .with_connection(|connection| {
                let certainty_is_unknown: bool = connection.query_row(
                    "SELECT provider_dispatch_certainty IS NULL FROM attempts
                     WHERE run_id=?1 AND attempt_id=?2",
                    params![run.to_string(), attempt.to_string()],
                    |row| row.get(0),
                )?;
                let version: i64 =
                    connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
                assert!(certainty_is_unknown);
                assert_eq!(version, crate::CURRENT_SCHEMA_VERSION);
                Ok(())
            })
            .unwrap();
    }

    #[test]
    fn tracked_replay_cannot_clear_dispatch_certainty() {
        let running = running_run(true);
        assert_eq!(certainty(&running).as_deref(), Some("not_dispatched"));
        running
            .store
            .mark_provider_dispatch_possible(
                CommandId::new(),
                running.run,
                running.attempt,
                running.fence,
            )
            .unwrap();
        running
            .store
            .start_attempt_with_dispatch_tracking(
                running.start_command,
                running.run,
                running.attempt,
                running.route.clone(),
                running.fence,
            )
            .unwrap();
        assert_eq!(certainty(&running).as_deref(), Some("may_have_dispatched"));
    }
}
