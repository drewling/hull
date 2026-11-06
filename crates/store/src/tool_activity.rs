use hull_core::{
    Actor, AggregateId, AttemptId, CommandId, DomainEvent, EventCursor, OwnerFence, RunId,
    ToolActivityCategory, ToolCallId, ToolCallNoDispatchOutcome,
};
use rusqlite::{OptionalExtension, TransactionBehavior, params};

use crate::{
    CommitReceipt, Store, StoreError, append_event, load_run_context, next_aggregate_version,
    payload_hash, replay_receipt, save_receipt, validate_fence, validate_run_owner_fence,
};

/// A definitive tool-call result produced before an effect intent was admitted.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RecordToolCallNotDispatchedInput {
    pub command_id: CommandId,
    pub run: RunId,
    pub attempt: AttemptId,
    pub call: ToolCallId,
    pub category: ToolActivityCategory,
    pub outcome: ToolCallNoDispatchOutcome,
    pub fence: OwnerFence,
}

impl Store {
    /// Persists a redacted pre-intent result, idempotently keyed by project/run/attempt/call.
    ///
    /// # Errors
    /// Returns an error for a stale owner, invalid run/attempt, existing effect intent, conflicting
    /// replay, or database failure. A cancellation result may be recorded after the run's atomic
    /// cancellation transition when its attempt is cancelled and the call has no effect record.
    #[allow(
        clippy::too_many_lines,
        reason = "Validation, idempotent replay, and the redacted event write must remain atomic in one transaction."
    )]
    pub fn record_tool_call_not_dispatched(
        &self,
        input: RecordToolCallNotDispatchedInput,
    ) -> Result<CommitReceipt, StoreError> {
        let payload = payload_hash(
            "record_tool_call_not_dispatched",
            &(
                input.run,
                input.attempt,
                input.call,
                input.category,
                input.outcome,
                input.fence,
            ),
        )?;
        self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let context = load_run_context(&transaction, input.run)?;
            if let Some(receipt) = replay_receipt(&transaction, input.command_id, &payload)? {
                return Ok(receipt);
            }
            let run_state: String = transaction
                .query_row(
                    "SELECT state FROM runs WHERE id=?1",
                    [input.run.to_string()],
                    |row| row.get(0),
                )
                .optional()?
                .ok_or(StoreError::RunNotFound)?;
            let cancelled_after_attempt = run_state == "cancelled"
                && input.outcome == ToolCallNoDispatchOutcome::Cancelled;
            let project = if cancelled_after_attempt {
                validate_fence(&transaction, input.fence)?;
                if context.owner != input.fence {
                    return Err(StoreError::WrongOwner);
                }
                context.scope.project()
            } else {
                validate_run_owner_fence(&transaction, input.run, input.fence)?
            };
            if context.scope.project() != project {
                return Err(StoreError::MalformedRecord);
            }
            let attempt_row: Option<(String, String, i64)> = transaction
                .query_row(
                    "SELECT state,owner_seat,owner_generation FROM attempts WHERE run_id=?1 AND attempt_id=?2",
                    params![input.run.to_string(), input.attempt.to_string()],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                )
                .optional()?;
            let Some((attempt_state, owner_seat, owner_generation)) = attempt_row else {
                return Err(StoreError::AttemptNotFound);
            };
            let attempt_owner_matches = owner_seat == input.fence.seat.to_string()
                && u64::try_from(owner_generation).ok() == Some(input.fence.generation.get());
            let valid_attempt_state = if cancelled_after_attempt {
                attempt_state == "cancelled" && attempt_owner_matches
            } else {
                attempt_state == "running"
            };
            if !valid_attempt_state {
                return Err(StoreError::InvalidTransition);
            }
            let effect_exists: bool = transaction.query_row(
                "SELECT EXISTS(SELECT 1 FROM effects WHERE run_id=?1 AND attempt_id=?2 AND call_id=?3)",
                params![input.run.to_string(), input.attempt.to_string(), input.call.to_string()],
                |row| row.get(0),
            )?;
            if effect_exists {
                return Err(StoreError::InvalidTransition);
            }
            let prior: Option<(String, String, i64)> = transaction
                .query_row(
                    "SELECT category_json,outcome_json,event_cursor FROM tool_call_no_dispatch WHERE project_id=?1 AND run_id=?2 AND attempt_id=?3 AND call_id=?4",
                    params![project.to_string(), input.run.to_string(), input.attempt.to_string(), input.call.to_string()],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                )
                .optional()?;
            let category = serde_json::to_string(&input.category)?;
            let outcome = serde_json::to_string(&input.outcome)?;
            if let Some((prior_category, prior_outcome, cursor)) = prior {
                if prior_category != category || prior_outcome != outcome {
                    return Err(StoreError::ToolActivityConflict);
                }
                let cursor = u64::try_from(cursor)
                    .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?;
                let receipt = CommitReceipt {
                    command_id: input.command_id,
                    first_cursor: Some(EventCursor::new(cursor)),
                    last_cursor: Some(EventCursor::new(cursor)),
                    task: Some(context.task),
                    queue_item: None,
                };
                save_receipt(&transaction, &payload, &receipt)?;
                transaction.commit()?;
                return Ok(receipt);
            }
            let cursor = append_event(
                &transaction,
                &context.scope,
                AggregateId::Run(input.run),
                next_aggregate_version(&transaction, "run", &input.run.to_string())?,
                input.command_id,
                Actor::Seat(input.fence.seat),
                DomainEvent::ToolCallNotDispatched {
                    run: input.run,
                    attempt: input.attempt,
                    call: input.call,
                    category: input.category,
                    outcome: input.outcome,
                },
            )?;
            transaction.execute(
                "INSERT INTO tool_call_no_dispatch(project_id,run_id,attempt_id,call_id,category_json,outcome_json,event_cursor) VALUES(?1,?2,?3,?4,?5,?6,?7)",
                params![
                    project.to_string(),
                    input.run.to_string(),
                    input.attempt.to_string(),
                    input.call.to_string(),
                    category,
                    outcome,
                    i64::try_from(cursor.get()).map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
                ],
            )?;
            let receipt = CommitReceipt {
                command_id: input.command_id,
                first_cursor: Some(cursor),
                last_cursor: Some(cursor),
                task: Some(context.task),
                queue_item: None,
            };
            save_receipt(&transaction, &payload, &receipt)?;
            transaction.commit()?;
            Ok(receipt)
        })
    }
}
