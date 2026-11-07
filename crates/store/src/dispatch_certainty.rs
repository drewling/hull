use super::{
    Actor, AggregateId, AttemptId, CommandId, CommitReceipt, DomainEvent, RunId, SeatId, Store,
    StoreError, TransactionBehavior, append_event, load_run_context, next_aggregate_version,
    payload_hash, replay_receipt, save_receipt, validate_run_attempt_owner,
};
use rusqlite::params;

impl Store {
    /// Durably marks a provider invocation uncertain before Runtime calls the provider.
    ///
    /// Each provider invocation uses its own command ID. An exact replay returns the prior receipt;
    /// a distinct invocation can only preserve or increase the certainty marker.
    ///
    /// # Errors
    /// Returns an error if the owner does not match the run, the attempt is not running, or the transaction
    /// cannot be committed.
    pub fn mark_provider_dispatch_possible(
        &self,
        command_id: CommandId,
        run: RunId,
        attempt: AttemptId,
        owner: SeatId,
    ) -> Result<CommitReceipt, StoreError> {
        let input_hash = payload_hash("provider_dispatch_possible.v2", &(run, attempt, owner))?;
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some(receipt) = replay_receipt(&transaction, command_id, &input_hash)? {
                transaction.commit()?;
                return Ok(receipt);
            }
            validate_run_attempt_owner(&transaction, run, attempt, owner)?;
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
                Actor::Seat(owner),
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
        AttemptId, AttemptRouteSnapshot, ContentHash, ProjectId, ProjectRelativePath, QueueItemId,
        RunContext, RunId, Scope, SeatId, SourceRevision, TaskId,
    };
    use rusqlite::params;
    use tempfile::TempDir;

    struct RunningRun {
        directory: TempDir,
        store: Store,
        run: RunId,
        attempt: AttemptId,
        owner: SeatId,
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
        let source_revision = SourceRevision::new(
            ProjectRelativePath::new("instructions.md").unwrap(),
            ContentHash::sha256(b"instructions"),
        );
        let run = RunId::new();
        store
            .begin_run(RunContext::new(
                run,
                task,
                Scope::new(project, None, None).unwrap(),
                seat,
                vec![source_revision.clone()],
            ))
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
        store
            .start_attempt(run, attempt, route.clone(), None)
            .unwrap();
        if tracked {
            store
                .mark_provider_dispatch_possible(command_id, run, attempt, seat)
                .unwrap();
        }
        RunningRun {
            directory,
            store,
            run,
            attempt,
            owner: seat,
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
    fn replayed_dispatch_receipt_preserves_certainty() {
        let running = running_run(true);
        assert_eq!(certainty(&running).as_deref(), Some("may_have_dispatched"));
        running
            .store
            .mark_provider_dispatch_possible(
                running.start_command,
                running.run,
                running.attempt,
                running.owner,
            )
            .unwrap();
        assert_eq!(certainty(&running).as_deref(), Some("may_have_dispatched"));
    }
}
