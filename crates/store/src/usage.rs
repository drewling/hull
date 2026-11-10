use super::{CommitReceipt, Store, StoreError, append_run_event, load_run};
use hull_core::{CommandId, DomainEvent, SeatId, UsageRecord, UsageStatus};
use rusqlite::{OptionalExtension, TransactionBehavior, params};

impl Store {
    /// Persists deduplicated usage independently of the attempt terminal outcome.
    ///
    /// Usage reports are deduplicated by attempt and report key. A late report can
    /// still improve usage for its original attempt, but cannot be attributed to another seat.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::UsageConflict`] for conflicting or invalid revisions,
    /// [`StoreError::WrongOwner`] for a mismatched attempt owner, or a database/serialization error.
    #[allow(clippy::too_many_lines)]
    pub fn record_usage(
        &self,
        command_id: CommandId,
        usage: UsageRecord,
        attempt_owner: SeatId,
    ) -> Result<CommitReceipt, StoreError> {
        if usage.report_key.trim().is_empty()
            || (usage.status == UsageStatus::Unknown
                && (usage.tokens.is_some() || usage.cost.is_some()))
        {
            return Err(StoreError::UsageConflict);
        }
        self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let record = load_run(&transaction, usage.run)?;
            if record.context.project() != usage.scope.map(|scope| scope.project()) {
                return Err(StoreError::WrongOwner);
            }
            if usage.attempt > record.attempt {
                return Err(StoreError::AttemptNotFound);
            }
            if attempt_owner != record.context.owner || usage.seat != record.context.owner {
                return Err(StoreError::WrongOwner);
            }
            if usage.attempt == record.attempt && usage.route.model != record.model {
                return Err(StoreError::InvalidTransition);
            }
            let prior: Option<(String, i64)> = transaction
                .query_row(
                    "SELECT payload_json,revision FROM usage_records WHERE run_id=?1 AND attempt=?2 AND report_key=?3",
                    params![usage.run.to_string(), usage.attempt.get(), &usage.report_key],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?;
            let revision = if let Some((prior, prior_revision)) = prior {
                let previous: UsageRecord = serde_json::from_str(&prior)?;
                if previous == usage {
                    let receipt = CommitReceipt {
                        last_cursor: None,
                    };
                    transaction.commit()?;
                    return Ok(receipt);
                }
                let immutable_match = previous.run == usage.run
                    && previous.attempt == usage.attempt
                    && previous.report_key == usage.report_key
                    && previous.scope == usage.scope
                    && previous.seat == usage.seat
                    && previous.route == usage.route
                    && previous.terminal_reason == usage.terminal_reason;
                let status_improves = matches!(
                    (previous.status, usage.status),
                    (UsageStatus::Unknown, UsageStatus::Estimated | UsageStatus::ProviderReported)
                        | (UsageStatus::Estimated, UsageStatus::ProviderReported)
                );
                if !immutable_match
                    || !status_improves
                {
                    return Err(StoreError::UsageConflict);
                }
                let revision = u32::try_from(prior_revision)
                    .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?
                    .checked_add(1)
                    .ok_or(StoreError::LimitExceeded)?;
                transaction.execute(
                    "UPDATE usage_records SET payload_json=?4,revision=?5 WHERE run_id=?1 AND attempt=?2 AND report_key=?3",
                    params![
                        usage.run.to_string(),
                        usage.attempt.get(),
                        &usage.report_key,
                        serde_json::to_string(&usage)?,
                        i64::from(revision),
                    ],
                )?;
                revision
            } else {
                transaction.execute(
                    "INSERT INTO usage_records(run_id,attempt,report_key,payload_json,revision) VALUES(?1,?2,?3,?4,1)",
                    params![
                        usage.run.to_string(),
                        usage.attempt.get(),
                        &usage.report_key,
                        serde_json::to_string(&usage)?,
                    ],
                )?;
                1
            };
            let cursor = append_run_event(
                &transaction,
                &record.context,
                command_id,
                DomainEvent::UsageRecorded { usage, revision },
            )?;
            let receipt = CommitReceipt {
                last_cursor: Some(cursor),
            };
            transaction.commit()?;
            Ok(receipt)
        })
    }
}
