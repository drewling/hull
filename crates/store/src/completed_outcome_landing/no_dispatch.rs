use hull_core::{Actor, AggregateId, CommandId, DomainEvent, EventCursor};
use rusqlite::{OptionalExtension, TransactionBehavior, params};

use crate::{
    CommitReceipt, ProjectOperationRef, RecordToolCallNotDispatchedInput, Store, StoreError,
    append_event, load_run_context, next_aggregate_version, payload_hash, replay_receipt,
    save_receipt,
};

use super::{CompletedOutcomeLandingInput, validate_landing_binding};

impl Store {
    /// Persists a pre-intent tool result authorized by an exact completed-work receipt.
    ///
    /// The completion receipt must bind the supplied run, attempt, owner, and outcome revision.
    /// This path records only the no-dispatch outcome and never marks a provider invocation as
    /// potentially dispatched.
    ///
    /// # Errors
    /// Returns an error for stale or mismatched completion evidence, an existing effect intent,
    /// conflicting replay, or database failure.
    #[allow(
        clippy::too_many_lines,
        reason = "Receipt validation, idempotency, effect exclusion, and event persistence must be atomic."
    )]
    pub fn record_completed_work_tool_call_not_dispatched(
        &self,
        input: RecordToolCallNotDispatchedInput,
        completion_command_id: CommandId,
        outcome_revision: u64,
        operation: &ProjectOperationRef,
    ) -> Result<CommitReceipt, StoreError> {
        let _operation_use = operation.enter_run(self, input.run)?;
        let payload = payload_hash(
            "record_completed_work_tool_call_not_dispatched_v1",
            &(
                input.run,
                input.attempt,
                input.call,
                input.category,
                input.outcome,
                input.fence,
                completion_command_id,
                outcome_revision,
            ),
        )?;
        self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            super::super::execution::validate_operation_run(
                &transaction,
                input.run,
                operation.project(),
            )?;

            let context = load_run_context(&transaction, input.run)?;
            if context.scope.project() != operation.project() {
                return Err(StoreError::InvalidOperationPermit);
            }
            let completion = CompletedOutcomeLandingInput {
                command_id: input.command_id,
                completion_command_id,
                run: input.run,
                attempt: input.attempt,
                fence: input.fence,
                outcome_revision,
            };
            validate_landing_binding(&transaction, &completion, operation.project())?;

            let effect_exists: bool = transaction.query_row(
                "SELECT EXISTS(SELECT 1 FROM effects WHERE run_id=?1 AND attempt_id=?2 AND call_id=?3)",
                params![input.run.to_string(), input.attempt.to_string(), input.call.to_string()],
                |row| row.get(0),
            )?;
            if effect_exists {
                return Err(StoreError::InvalidTransition);
            }

            if let Some(receipt) = replay_receipt(&transaction, input.command_id, &payload)? {
                return Ok(receipt);
            }

            let project = operation.project();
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
                let cursor = EventCursor::new(cursor);
                let receipt = CommitReceipt {
                    command_id: input.command_id,
                    first_cursor: Some(cursor),
                    last_cursor: Some(cursor),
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
                    i64::try_from(cursor.get())
                        .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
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
