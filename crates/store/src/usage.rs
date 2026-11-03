use super::recovery_gate::ProjectOperationRef;
use super::{
    CommitReceipt, Store, StoreError, append_event, load_run_context, next_aggregate_version,
    parse_id, payload_hash, replay_receipt, save_receipt,
};
use hull_core::{
    Actor, AggregateId, AttemptRouteSnapshot, CommandId, DomainEvent, Generation, OwnerFence,
    UsageRecord, UsageStatus,
};
use rusqlite::{OptionalExtension, TransactionBehavior, params};

impl Store {
    /// Persists deduplicated usage independently of the attempt terminal outcome.
    ///
    /// Usage reports are authorized by the immutable fence stored for the attempt. Late reports
    /// remain valid after that generation has expired, but a different generation is rejected.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::UsageConflict`] for conflicting or invalid revisions,
    /// [`StoreError::WrongOwner`] for a mismatched attempt fence, or a database/serialization error.
    #[allow(clippy::too_many_lines)]
    pub fn record_usage(
        &self,
        command_id: CommandId,
        usage: UsageRecord,
        attempt_fence: OwnerFence,
        operation: &ProjectOperationRef,
    ) -> Result<CommitReceipt, StoreError> {
        let _operation_use = operation.enter_run(self, usage.run)?;
        let payload_hash = payload_hash("record_usage", &(&usage, attempt_fence))?;
        if usage.report_key.trim().is_empty()
            || (usage.status == UsageStatus::Unknown
                && (usage.tokens.is_some() || usage.cost.is_some()))
        {
            return Err(StoreError::UsageConflict);
        }
        self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let context = load_run_context(&transaction, usage.run)?;
            super::execution::validate_operation_run(&transaction, usage.run, operation.project())?;
            if usage.scope != context.scope {
                return Err(StoreError::WrongOwner);
            }
            let attempt_row: Option<(String, String, i64)> = transaction
                .query_row(
                    "SELECT route_json,owner_seat,owner_generation FROM attempts WHERE run_id=?1 AND attempt_id=?2",
                    params![usage.run.to_string(), usage.attempt.to_string()],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                )
                .optional()?;
            let Some((route_json, attempt_owner, attempt_generation)) = attempt_row else {
                return Err(StoreError::AttemptNotFound);
            };
            let route: AttemptRouteSnapshot = serde_json::from_str(&route_json)?;
            let persisted_fence = OwnerFence {
                seat: parse_id(&attempt_owner)?,
                generation: Generation::new(
                    u64::try_from(attempt_generation).map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
                )
                .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
            };
            if attempt_fence != persisted_fence || usage.seat != persisted_fence.seat {
                return Err(StoreError::WrongOwner);
            }
            if usage.route.provider != route.provider || usage.route.model != route.model {
                return Err(StoreError::InvalidTransition);
            }
            if let Some(receipt) = replay_receipt(&transaction, command_id, &payload_hash)? {
                return Ok(receipt);
            }
            let prior: Option<(String, i64)> = transaction
                .query_row(
                    "SELECT payload_json,revision FROM usage_records WHERE run_id=?1 AND attempt_id=?2 AND report_key=?3",
                    params![usage.run.to_string(), usage.attempt.to_string(), &usage.report_key],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?;
            let revision = if let Some((prior, prior_revision)) = prior {
                let previous: UsageRecord = serde_json::from_str(&prior)?;
                if previous == usage {
                    let receipt = CommitReceipt {
                        command_id,
                        first_cursor: None,
                        last_cursor: None,
                        task: Some(context.task),
                        queue_item: None,
                    };
                    save_receipt(&transaction, &payload_hash, &receipt)?;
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
                    "UPDATE usage_records SET payload_json=?4,revision=?5 WHERE run_id=?1 AND attempt_id=?2 AND report_key=?3",
                    params![
                        usage.run.to_string(),
                        usage.attempt.to_string(),
                        &usage.report_key,
                        serde_json::to_string(&usage)?,
                        i64::from(revision),
                    ],
                )?;
                revision
            } else {
                transaction.execute(
                    "INSERT INTO usage_records(run_id,attempt_id,report_key,payload_json,revision) VALUES(?1,?2,?3,?4,1)",
                    params![
                        usage.run.to_string(),
                        usage.attempt.to_string(),
                        &usage.report_key,
                        serde_json::to_string(&usage)?,
                    ],
                )?;
                1
            };
            let cursor = append_event(
                &transaction,
                &context.scope,
                AggregateId::Run(usage.run),
                next_aggregate_version(&transaction, "run", &usage.run.to_string())?,
                command_id,
                Actor::Seat(usage.seat),
                DomainEvent::UsageRecorded { usage, revision },
            )?;
            let receipt = CommitReceipt {
                command_id,
                first_cursor: Some(cursor),
                last_cursor: Some(cursor),
                task: Some(context.task),
                queue_item: None,
            };
            save_receipt(&transaction, &payload_hash, &receipt)?;
            transaction.commit()?;
            Ok(receipt)
        })
    }
}
