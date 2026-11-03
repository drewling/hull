use super::run_state::execution_source_queue_item_id;
use super::{
    Actor, AggregateId, AttemptId, CommandId, CommitReceipt, ContentHash, DomainEvent, EffectId,
    Generation, OwnerFence, ProjectId, ProjectOperationRef, RecoveryRef, RunContext, RunId, SeatId,
    Store, StoreError, Timestamp, ToolCallId, ToolOutcome, append_event, load_run_context,
    next_aggregate_version, parse_id, payload_hash, replay_receipt, save_receipt, validate_fence,
    validate_run_owner_fence,
};
use rusqlite::{OptionalExtension, TransactionBehavior, params};

type EffectSettlementRow = (String, Option<String>, Option<i64>, Option<String>, String);

impl Store {
    /// Settles ambiguous effects from abandoned running runs without redispatching them.
    ///
    /// The caller must own project recovery. A definitive late receipt wins a race with this
    /// reconciliation and is never downgraded to unknown.
    ///
    /// # Errors
    ///
    /// Returns an error when the recovery permit is invalid, the bounded effect set is too large,
    /// a persisted dispatch fence is malformed, or a settlement fails.
    pub fn settle_abandoned_effects_for_project(
        &self,
        project: ProjectId,
        max_records: usize,
        recovery: &RecoveryRef,
    ) -> Result<(), StoreError> {
        let _recovery_use = recovery.enter(self, project)?;
        if max_records == 0 || max_records > 10_000 {
            return Err(StoreError::LimitExceeded);
        }
        let query_limit =
            i64::try_from(max_records.saturating_add(1)).map_err(|_| StoreError::LimitExceeded)?;
        let effects = self.with_connection(|connection| {
            let mut statement = connection.prepare(
                "SELECT e.effect_id,e.dispatch_seat,e.dispatch_generation
                 FROM effects e JOIN runs r ON r.id=e.run_id
                 WHERE r.project_id=?1 AND r.state='running' AND e.state IN ('dispatched','unknown')
                 ORDER BY e.rowid LIMIT ?2",
            )?;
            let rows = statement.query_map(params![project.to_string(), query_limit], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, Option<String>>(1)?,
                    row.get::<_, Option<i64>>(2)?,
                ))
            })?;
            let mut effects = Vec::new();
            for row in rows {
                if effects.len() == max_records {
                    return Err(StoreError::LimitExceeded);
                }
                effects.push(row?);
            }
            Ok(effects)
        })?;

        for (effect, seat, generation) in effects {
            let generation = u64::try_from(generation.ok_or(StoreError::MalformedRecord)?)
                .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?;
            let generation = Generation::new(generation)
                .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?;
            let fence = OwnerFence::new(
                parse_id::<SeatId>(seat.as_deref().ok_or(StoreError::MalformedRecord)?)?,
                generation,
            );
            match self.settle_effect(
                CommandId::new(),
                parse_id::<EffectId>(&effect)?,
                ToolOutcome::Unknown {
                    reason: "Runtime stopped before receiving the tool result".to_owned(),
                },
                fence,
            ) {
                Ok(_) | Err(StoreError::EffectOutcomeConflict) => {}
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }

    /// Records a tool-effect intent before any external dispatch is authorized.
    ///
    /// # Errors
    ///
    /// Returns a typed store error if the operation permit, run, attempt, fence, or effect
    /// transition is invalid, or if persistence fails.
    #[allow(clippy::too_many_arguments)]
    pub fn record_effect_intent(
        &self,
        command_id: CommandId,
        run: RunId,
        attempt: AttemptId,
        effect: EffectId,
        call: ToolCallId,
        tool_name: &str,
        arguments_hash: ContentHash,
        fence: OwnerFence,
        operation: &ProjectOperationRef,
    ) -> Result<CommitReceipt, StoreError> {
        self.record_effect_intent_inner(
            command_id,
            run,
            attempt,
            effect,
            call,
            tool_name,
            arguments_hash,
            fence,
            operation,
            None,
        )
    }

    /// Records a structural team-tool effect only while the run owner is the active project lead.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::ProjectLeadUnavailable`] when the run owner is not the active lead,
    /// or the underlying effect admission fails.
    #[allow(clippy::too_many_arguments)]
    pub fn record_project_lead_effect_intent(
        &self,
        command_id: CommandId,
        run: RunId,
        attempt: AttemptId,
        effect: EffectId,
        call: ToolCallId,
        tool_name: &str,
        arguments_hash: ContentHash,
        fence: OwnerFence,
        operation: &ProjectOperationRef,
        project: ProjectId,
    ) -> Result<CommitReceipt, StoreError> {
        self.record_effect_intent_inner(
            command_id,
            run,
            attempt,
            effect,
            call,
            tool_name,
            arguments_hash,
            fence,
            operation,
            Some(project),
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn record_effect_intent_inner(
        &self,
        command_id: CommandId,
        run: RunId,
        attempt: AttemptId,
        effect: EffectId,
        call: ToolCallId,
        tool_name: &str,
        arguments_hash: ContentHash,
        fence: OwnerFence,
        operation: &ProjectOperationRef,
        required_lead_project: Option<ProjectId>,
    ) -> Result<CommitReceipt, StoreError> {
        let _operation_use = operation.enter_run(self, run)?;
        let payload_hash = payload_hash(
            "record_effect_intent",
            &(
                run,
                attempt,
                effect,
                call,
                tool_name,
                &arguments_hash,
                fence,
            ),
        )?;
        self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            super::execution::validate_operation_run(&transaction, run, operation.project())?;
            if let Some(receipt) = replay_receipt(&transaction, command_id, &payload_hash)? {
                return Ok(receipt);
            }
            validate_run_owner_fence(&transaction, run, fence)?;
            let context = load_run_context(&transaction, run)?;
            if let Some(project) = required_lead_project
                && (context.scope.project() != project
                    || !super::project_lead::lead_matches(&transaction, project, fence.seat)?)
            {
                return Err(StoreError::ProjectLeadUnavailable);
            }
            super::seat_view::ensure_automatic_admission(
                &transaction,
                context.scope.project(),
                fence.seat,
                Timestamp::now(),
            )?;
            let _source_queue_item =
                execution_source_queue_item_id(&transaction, context.task, fence.seat)?;
            let attempt_state: Option<String> = transaction
                .query_row(
                    "SELECT state FROM attempts WHERE run_id=?1 AND attempt_id=?2",
                    params![run.to_string(), attempt.to_string()],
                    |row| row.get(0),
                )
                .optional()?;
            if attempt_state.as_deref() != Some("running") {
                return Err(if attempt_state.is_some() {
                    StoreError::InvalidTransition
                } else {
                    StoreError::AttemptNotFound
                });
            }
            let duplicate_no_dispatch: bool = transaction.query_row(
                "SELECT EXISTS(SELECT 1 FROM tool_call_no_dispatch WHERE project_id=?1 AND run_id=?2 AND attempt_id=?3 AND call_id=?4)",
                params![context.scope.project().to_string(), run.to_string(), attempt.to_string(), call.to_string()],
                |row| row.get(0),
            )?;
            if duplicate_no_dispatch {
                return Err(StoreError::InvalidTransition);
            }
            transaction.execute(
                "INSERT INTO effects(effect_id,run_id,attempt_id,call_id,tool_name,arguments_hash,state) VALUES(?1,?2,?3,?4,?5,?6,'intent')",
                params![effect.to_string(), run.to_string(), attempt.to_string(), call.to_string(), tool_name, arguments_hash.as_str()],
            )?;
            let cursor = append_event(
                &transaction,
                &context.scope,
                AggregateId::Effect(effect),
                1,
                command_id,
                Actor::Seat(fence.seat),
                DomainEvent::EffectIntent { run, attempt, effect, call, tool_name: tool_name.to_owned(), arguments_hash },
            )?;
            let receipt = CommitReceipt { command_id, first_cursor: Some(cursor), last_cursor: Some(cursor), task: Some(context.task), queue_item: None };
            save_receipt(&transaction, &payload_hash, &receipt)?;
            transaction.commit()?;
            Ok(receipt)
        })
    }

    /// Atomically records dispatch admission only while the run, attempt and owner fence remain active.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::EffectNotFound`] for an unknown effect,
    /// [`StoreError::InvalidTransition`] for a non-running run/attempt, or a permit, fence, or
    /// database error.
    pub fn mark_effect_dispatched(
        &self,
        command_id: CommandId,
        effect: EffectId,
        fence: OwnerFence,
        operation: &ProjectOperationRef,
    ) -> Result<CommitReceipt, StoreError> {
        let run = self.with_connection(|connection| {
            let run: Option<String> = connection
                .query_row(
                    "SELECT run_id FROM effects WHERE effect_id=?1",
                    [effect.to_string()],
                    |row| row.get(0),
                )
                .optional()?;
            let Some(run) = run else {
                return Err(StoreError::EffectNotFound);
            };
            parse_id::<RunId>(&run)
        })?;
        let _operation_use = operation.enter_run(self, run)?;
        let payload_hash = payload_hash("mark_effect_dispatched", &(effect, fence))?;
        self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let row: Option<(String, String, String)> = transaction
                .query_row(
                    "SELECT e.run_id,e.attempt_id,e.state FROM effects e WHERE e.effect_id=?1",
                    [effect.to_string()],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                )
                .optional()?;
            let Some((run, attempt, state)) = row else {
                return Err(StoreError::EffectNotFound);
            };
            let run = parse_id::<RunId>(&run)?;
            super::execution::validate_operation_run(&transaction, run, operation.project())?;
            if let Some(receipt) = replay_receipt(&transaction, command_id, &payload_hash)? {
                return Ok(receipt);
            }
            validate_fence(&transaction, fence)?;
            if state != "intent" {
                return Err(StoreError::InvalidTransition);
            }
            let project = validate_run_owner_fence(&transaction, run, fence)?;
            super::seat_view::ensure_automatic_admission(
                &transaction,
                project,
                fence.seat,
                Timestamp::now(),
            )?;
            let context = load_run_context(&transaction, run)?;
            let _source_queue_item =
                execution_source_queue_item_id(&transaction, context.task, fence.seat)?;
            let attempt_state: String = transaction.query_row(
                "SELECT state FROM attempts WHERE run_id=?1 AND attempt_id=?2",
                params![run.to_string(), attempt],
                |row| row.get(0),
            )?;
            if attempt_state != "running" {
                return Err(StoreError::InvalidTransition);
            }
            transaction.execute(
                "UPDATE effects SET state='dispatched',dispatch_seat=?2,dispatch_generation=?3 WHERE effect_id=?1 AND state='intent'",
                params![effect.to_string(), fence.seat.to_string(), i64::try_from(fence.generation.get()).map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?],
            )?;
            let context = load_run_context(&transaction, run)?;
            let cursor = append_event(
                &transaction,
                &context.scope,
                AggregateId::Effect(effect),
                next_aggregate_version(&transaction, "effect", &effect.to_string())?,
                command_id,
                Actor::Seat(fence.seat),
                DomainEvent::EffectDispatchAdmitted {
                    run,
                    attempt: parse_id(&attempt)?,
                    effect,
                },
            )?;
            let receipt = CommitReceipt { command_id, first_cursor: Some(cursor), last_cursor: Some(cursor), task: Some(context.task), queue_item: None };
            save_receipt(&transaction, &payload_hash, &receipt)?;
            transaction.commit()?;
            Ok(receipt)
        })
    }

    /// Settles an admitted effect, accepting a matching late receipt after ownership changes.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::EffectNotDispatched`] before dispatch admission,
    /// [`StoreError::EffectOutcomeConflict`] for a conflicting receipt, or an identity/database
    /// error.
    pub fn settle_effect(
        &self,
        command_id: CommandId,
        effect: EffectId,
        outcome: ToolOutcome,
        recorded_dispatch_fence: OwnerFence,
    ) -> Result<CommitReceipt, StoreError> {
        let payload_hash = payload_hash(
            "settle_effect",
            &(effect, &outcome, recorded_dispatch_fence),
        )?;
        self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some(receipt) = replay_receipt(&transaction, command_id, &payload_hash)? {
                return Ok(receipt);
            }
            let row: Option<EffectSettlementRow> = transaction
                .query_row(
                    "SELECT e.state,e.dispatch_seat,e.dispatch_generation,e.outcome_json,r.context_json FROM effects e JOIN runs r ON r.id=e.run_id WHERE e.effect_id=?1",
                    [effect.to_string()],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?)),
                )
                .optional()?;
            let Some((state, seat, generation, prior_outcome, context_json)) = row else {
                return Err(StoreError::EffectNotFound);
            };
            if state == "intent" {
                return Err(StoreError::EffectNotDispatched);
            }
            let persisted_fence = seat
                .zip(generation)
                .map(|(seat, generation)| -> Result<OwnerFence, StoreError> {
                    Ok(OwnerFence::new(
                        parse_id(&seat)?,
                        Generation::new(
                            u64::try_from(generation)
                                .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
                        )
                        .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
                    ))
                })
                .transpose()?
                .ok_or(StoreError::MalformedRecord)?;
            if persisted_fence != recorded_dispatch_fence {
                return Err(StoreError::StaleFence);
            }
            if state == "settled" {
                let existing: ToolOutcome = serde_json::from_str(
                    prior_outcome.as_deref().ok_or(StoreError::MalformedRecord)?,
                )?;
                if existing == outcome {
                    let receipt = CommitReceipt { command_id, first_cursor: None, last_cursor: None, task: None, queue_item: None };
                    save_receipt(&transaction, &payload_hash, &receipt)?;
                    transaction.commit()?;
                    return Ok(receipt);
                }
                if !matches!(existing, ToolOutcome::Unknown { .. })
                    || matches!(outcome, ToolOutcome::Unknown { .. })
                {
                    return Err(StoreError::EffectOutcomeConflict);
                }
                let context: RunContext = serde_json::from_str(&context_json)?;
                transaction.execute(
                    "UPDATE effects SET outcome_json=?2 WHERE effect_id=?1 AND state='settled'",
                    params![effect.to_string(), serde_json::to_string(&outcome)?],
                )?;
                let cursor = append_event(
                    &transaction,
                    &context.scope,
                    AggregateId::Effect(effect),
                    next_aggregate_version(&transaction, "effect", &effect.to_string())?,
                    command_id,
                    Actor::Seat(recorded_dispatch_fence.seat),
                    DomainEvent::EffectSettled { effect, outcome },
                )?;
                let receipt = CommitReceipt { command_id, first_cursor: Some(cursor), last_cursor: Some(cursor), task: Some(context.task), queue_item: None };
                save_receipt(&transaction, &payload_hash, &receipt)?;
                transaction.commit()?;
                return Ok(receipt);
            }
            if state != "dispatched" && state != "unknown" {
                return Err(StoreError::InvalidTransition);
            }
            let context: RunContext = serde_json::from_str(&context_json)?;
            transaction.execute(
                "UPDATE effects SET state='settled',outcome_json=?2 WHERE effect_id=?1 AND state IN ('dispatched','unknown')",
                params![effect.to_string(), serde_json::to_string(&outcome)?],
            )?;
            let cursor = append_event(
                &transaction,
                &context.scope,
                AggregateId::Effect(effect),
                next_aggregate_version(&transaction, "effect", &effect.to_string())?,
                command_id,
                Actor::Seat(recorded_dispatch_fence.seat),
                DomainEvent::EffectSettled { effect, outcome },
            )?;
            let receipt = CommitReceipt { command_id, first_cursor: Some(cursor), last_cursor: Some(cursor), task: Some(context.task), queue_item: None };
            save_receipt(&transaction, &payload_hash, &receipt)?;
            transaction.commit()?;
            Ok(receipt)
        })
    }
}
