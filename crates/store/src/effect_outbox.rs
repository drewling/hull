use super::run_state::execution_source_queue_item_id;
use super::{
    Actor, AggregateId, AttemptId, CommandId, CommitReceipt, ContentHash, DomainEvent, EffectId,
    EffectSettlementProgress, Generation, OwnerFence, ProjectId, RunContext, RunId, SeatId, Store,
    StoreError, Timestamp, ToolCallId, ToolOutcome, append_event, load_run_context,
    next_aggregate_version, parse_id, payload_hash, replay_receipt, save_receipt,
    validate_run_owner,
};
use rusqlite::{OptionalExtension, TransactionBehavior, params};

type EffectSettlementRow = (String, Option<String>, Option<String>, String);

impl Store {
    /// Settles ambiguous effects from abandoned running runs without redispatching them.
    ///
    /// A definitive late receipt wins a race with this reconciliation and is never downgraded to
    /// unknown.
    ///
    /// Settles at most `max_records` effects. Repeating the call resumes from unsettled effects
    /// because settled rows are no longer eligible for this scan.
    ///
    /// # Errors
    ///
    /// Returns an error when the per-call bound is invalid, a persisted dispatch fence is
    /// malformed, or a settlement fails.
    pub fn settle_abandoned_effects_for_project(
        &self,
        project: ProjectId,
        max_records: usize,
    ) -> Result<EffectSettlementProgress, StoreError> {
        if max_records == 0 || max_records > 10_000 {
            return Err(StoreError::LimitExceeded);
        }
        let query_limit = i64::try_from(max_records).map_err(|_| StoreError::LimitExceeded)?;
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
            rows.collect::<Result<Vec<_>, _>>()
                .map_err(StoreError::from)
        })?;

        let scanned = effects.len();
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
        let remaining = self.with_connection(|connection| {
            let remaining: i64 = connection.query_row(
                "SELECT COUNT(*) FROM effects e JOIN runs r ON r.id=e.run_id
                 WHERE r.project_id=?1 AND r.state='running' AND e.state IN ('dispatched','unknown')",
                [project.to_string()],
                |row| row.get(0),
            )?;
            usize::try_from(remaining)
                .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))
        })?;
        Ok(EffectSettlementProgress { scanned, remaining })
    }

    /// Records a tool-effect intent before any external dispatch is authorized.
    ///
    /// # Errors
    ///
    /// Returns a typed store error if the run, attempt, fence, or effect transition is invalid,
    /// or if persistence fails.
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
        required_lead_project: Option<ProjectId>,
    ) -> Result<CommitReceipt, StoreError> {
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
            if let Some(receipt) = replay_receipt(&transaction, command_id, &payload_hash)? {
                return Ok(receipt);
            }
            let context = load_run_context(&transaction, run)?;
            let project = context.scope.project();
            validate_run_owner(&transaction, run, project, fence)?;
            let task = context.task;
            if let Some(project) = required_lead_project
                && (context.scope.project() != project
                    || !super::project_lead::lead_matches(&transaction, project, fence.seat)?)
            {
                return Err(StoreError::ProjectLeadUnavailable);
            }
            if context.scope.project() != project {
                return Err(StoreError::MalformedRecord);
            }
            super::seat_view::ensure_automatic_admission(
                &transaction,
                project,
                fence.seat,
                Timestamp::now(),
            )?;
            let _source_queue_item = execution_source_queue_item_id(&transaction, task, fence.seat)?;
            let attempt_text = attempt.to_string();
            let attempt_state: Option<(String, Option<String>, String)> = transaction
                .query_row(
                    "SELECT a.state,r.current_attempt_id,r.state FROM attempts a JOIN runs r ON r.id=a.run_id WHERE a.run_id=?1 AND a.attempt_id=?2",
                    params![run.to_string(), attempt_text],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                )
                .optional()?;
            let Some((attempt_state, current_attempt, run_state)) = attempt_state else {
                return Err(StoreError::AttemptNotFound);
            };
            if attempt_state != "running"
                || run_state != "running"
                || current_attempt.as_deref() != Some(attempt_text.as_str())
            {
                return Err(StoreError::InvalidTransition);
            }
            let duplicate_no_dispatch: bool = transaction.query_row(
                "SELECT EXISTS(SELECT 1 FROM tool_call_no_dispatch WHERE project_id=?1 AND run_id=?2 AND attempt_id=?3 AND call_id=?4)",
                params![project.to_string(), run.to_string(), attempt.to_string(), call.to_string()],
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
    /// [`StoreError::InvalidTransition`] for a non-running run/attempt, a fence, or a
    /// database error.
    pub fn mark_effect_dispatched(
        &self,
        command_id: CommandId,
        effect: EffectId,
        fence: OwnerFence,
    ) -> Result<CommitReceipt, StoreError> {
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
            if let Some(receipt) = replay_receipt(&transaction, command_id, &payload_hash)? {
                return Ok(receipt);
            }
            if state != "intent" {
                return Err(StoreError::InvalidTransition);
            }
            let context = load_run_context(&transaction, run)?;
            let project = context.scope.project();
            validate_run_owner(&transaction, run, project, fence)?;
            super::seat_view::ensure_automatic_admission(
                &transaction,
                project,
                fence.seat,
                Timestamp::now(),
            )?;
            let task = context.task;
            let _source_queue_item = execution_source_queue_item_id(&transaction, task, fence.seat)?;
            let attempt_state: (String, Option<String>, String) = transaction.query_row(
                "SELECT a.state,r.current_attempt_id,r.state FROM attempts a JOIN runs r ON r.id=a.run_id WHERE a.run_id=?1 AND a.attempt_id=?2",
                params![run.to_string(), attempt],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )?;
            if attempt_state.0 != "running"
                || attempt_state.2 != "running"
                || attempt_state.1.as_deref() != Some(attempt.as_str())
            {
                return Err(StoreError::InvalidTransition);
            }
            transaction.execute(
                "UPDATE effects SET state='dispatched',dispatch_seat=?2,dispatch_generation=?3 WHERE effect_id=?1 AND state='intent'",
                params![effect.to_string(), fence.seat.to_string(), i64::try_from(fence.generation.get()).map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?],
            )?;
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
                    "SELECT e.state,e.dispatch_seat,e.outcome_json,r.context_json FROM effects e JOIN runs r ON r.id=e.run_id WHERE e.effect_id=?1",
                    [effect.to_string()],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
                )
                .optional()?;
            let Some((state, seat, prior_outcome, context_json)) = row else {
                return Err(StoreError::EffectNotFound);
            };
            if state == "intent" {
                return Err(StoreError::EffectNotDispatched);
            }
            let dispatch_seat = parse_id::<SeatId>(seat.as_deref().ok_or(StoreError::MalformedRecord)?)?;
            if dispatch_seat != recorded_dispatch_fence.seat {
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
