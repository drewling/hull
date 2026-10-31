use super::{
    Actor, AggregateId, AttemptId, AttemptRouteSnapshot, AttemptState, CommandId, CommitReceipt,
    ContextTranscriptSnapshot, ContentHash, DomainEvent, GenerateAdmission, GeneratePayloadHashV1,
    OwnerFence, ProjectOperationRef, RunId, RunState, Store, StoreError, TranscriptRecord,
    TransactionBehavior, append_event, load_run_context, next_aggregate_version, parse_id,
    payload_hash, replay_receipt, save_receipt,
    start_attempt_in_transaction, validate_run_attempt_fence, validate_unblocked_pending_obligation,
};
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use super::run_state::ensure_no_unsettled_effects;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderDispatchCertainty {
    NotDispatched,
    MayHaveDispatched,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BlockInterruptedRunInput {
    pub command_id: CommandId,
    pub run: RunId,
    pub attempt: AttemptId,
    pub fence: OwnerFence,
    pub transcript_records: Vec<TranscriptRecord>,
    pub transcript_snapshot: ContextTranscriptSnapshot,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ResumeBlockedGenerateInput {
    pub command_id: CommandId,
    pub external_payload_hash: GeneratePayloadHashV1,
    pub run: RunId,
    pub attempt: AttemptId,
    pub route: AttemptRouteSnapshot,
    pub fence: OwnerFence,
    pub transcript_records: Vec<TranscriptRecord>,
    pub transcript_snapshot: ContextTranscriptSnapshot,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct BlockedRunResumeStatus {
    pub interrupted_attempt: AttemptId,
    pub eligibility: BlockedRunResumeEligibility,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BlockedRunResumeEligibility {
    Safe,
    Unavailable {
        reasons: Vec<BlockedRunResumeUnavailableReason>,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BlockedRunResumeUnavailableReason {
    DispatchCertaintyUnknown,
    ProviderMayHaveDispatched,
    UnsettledEffects,
}

impl Store {
    /// Reads whether a durable blocked run is eligible for a safe same-run continuation.
    ///
    /// This is an advisory snapshot for Runtime and UI presentation. Admission repeats the
    /// certainty check atomically and remains authoritative.
    pub fn blocked_run_resume_status(
        &self,
        run: RunId,
    ) -> Result<Option<BlockedRunResumeStatus>, StoreError> {
        self.with_connection(|connection| {
            let transaction = connection.unchecked_transaction()?;
            let marker: Option<(String, String, Option<String>)> = transaction
                .query_row(
                    "SELECT r.state,b.attempt_id,r.current_attempt_id
                     FROM blocked_run_resumes b JOIN runs r ON r.id=b.run_id
                     WHERE b.run_id=?1",
                    [run.to_string()],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                )
                .optional()?;
            let Some((state, attempt, current_attempt)) = marker else {
                transaction.commit()?;
                return Ok(None);
            };
            if state != "interrupted" || current_attempt.is_some() {
                return Err(StoreError::MalformedRecord);
            }
            let (has_unknown, may_have_dispatched, has_unsettled_effect): (bool, bool, bool) = transaction.query_row(
                "SELECT
                    EXISTS(SELECT 1 FROM attempts WHERE run_id=?1
                        AND provider_dispatch_certainty IS NULL),
                    EXISTS(SELECT 1 FROM attempts WHERE run_id=?1
                        AND provider_dispatch_certainty='may_have_dispatched'),
                    EXISTS(SELECT 1 FROM effects WHERE run_id=?1
                        AND state IN ('intent','dispatched','unknown'))",
                [run.to_string()],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )?;
            let mut reasons = Vec::new();
            if has_unknown {
                reasons.push(BlockedRunResumeUnavailableReason::DispatchCertaintyUnknown);
            }
            if may_have_dispatched {
                reasons.push(BlockedRunResumeUnavailableReason::ProviderMayHaveDispatched);
            }
            if has_unsettled_effect {
                reasons.push(BlockedRunResumeUnavailableReason::UnsettledEffects);
            }
            let eligibility = if reasons.is_empty() {
                BlockedRunResumeEligibility::Safe
            } else {
                BlockedRunResumeEligibility::Unavailable { reasons }
            };
            let status = BlockedRunResumeStatus {
                interrupted_attempt: parse_id(&attempt)?,
                eligibility,
            };
            transaction.commit()?;
            Ok(Some(status))
        })
    }

    /// Durably marks a provider invocation uncertain before Runtime calls the provider.
    ///
    /// Each provider invocation uses its own command ID. An exact replay returns the prior receipt;
    /// a distinct invocation can only preserve or increase the certainty marker.
    pub fn mark_provider_dispatch_possible(
        &self,
        command_id: CommandId,
        run: RunId,
        attempt: AttemptId,
        fence: OwnerFence,
        operation: &ProjectOperationRef,
    ) -> Result<CommitReceipt, StoreError> {
        self.ensure_run_exists(run)?;
        let _operation_use = operation.enter_run(self, run)?;
        let input_hash = payload_hash("provider_dispatch_possible.v1", &(run, attempt, fence))?;
        self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            super::execution::validate_operation_run(&transaction, run, operation.project())?;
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

    /// Atomically interrupts an attempt and records the exact transcript snapshot that blocked it.
    ///
    /// The supplied ordered records and snapshot must still match Store's transcript in the same
    /// transaction. Runtime remains responsible for validating referenced artifact bytes.
    pub fn block_interrupted_run(
        &self,
        input: &BlockInterruptedRunInput,
        operation: &ProjectOperationRef,
    ) -> Result<CommitReceipt, StoreError> {
        self.ensure_run_exists(input.run)?;
        let _operation_use = operation.enter_run(self, input.run)?;
        let input_hash = payload_hash(
            "block_interrupted_run.v1",
            &(
                input.command_id,
                input.run,
                input.attempt,
                input.fence,
                &input.transcript_records,
                input.transcript_snapshot.high_water,
                &input.transcript_snapshot.fingerprint,
            ),
        )?;
        self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            super::execution::validate_operation_run(&transaction, input.run, operation.project())?;
            if let Some(receipt) = replay_receipt(&transaction, input.command_id, &input_hash)? {
                transaction.commit()?;
                return Ok(receipt);
            }
            validate_run_attempt_fence(&transaction, input.run, input.attempt, input.fence)?;
            let context = load_run_context(&transaction, input.run)?;
            validate_unblocked_pending_obligation(&transaction, context.task, input.fence.seat)?;
            verify_transcript_pin(
                &transaction,
                input.run,
                &input.transcript_records,
                &input.transcript_snapshot,
            )?;
            ensure_no_unsettled_effects(&transaction, input.run)?;

            let run_changed = transaction.execute(
                "UPDATE runs SET state='interrupted',current_attempt_id=NULL
                 WHERE id=?1 AND state='running' AND current_attempt_id=?2",
                params![input.run.to_string(), input.attempt.to_string()],
            )?;
            let attempt_changed = transaction.execute(
                "UPDATE attempts SET state='interrupted'
                 WHERE run_id=?1 AND attempt_id=?2 AND state='running'",
                params![input.run.to_string(), input.attempt.to_string()],
            )?;
            if run_changed != 1 || attempt_changed != 1 {
                return Err(StoreError::InvalidTransition);
            }
            super::routine::occurrence_run_transition(
                &transaction,
                context.scope.project(),
                input.run,
                RunState::Interrupted,
                super::Timestamp::now(),
            )?;
            let run_cursor = append_event(
                &transaction,
                &context.scope,
                AggregateId::Run(input.run),
                next_aggregate_version(&transaction, "run", &input.run.to_string())?,
                input.command_id,
                Actor::Seat(input.fence.seat),
                DomainEvent::RunTransitioned {
                    run: input.run,
                    state: RunState::Interrupted,
                },
            )?;
            let attempt_cursor = append_event(
                &transaction,
                &context.scope,
                AggregateId::Attempt(input.attempt),
                next_aggregate_version(&transaction, "attempt", &input.attempt.to_string())?,
                input.command_id,
                Actor::Seat(input.fence.seat),
                DomainEvent::AttemptTransitioned {
                    run: input.run,
                    attempt: input.attempt,
                    state: AttemptState::Interrupted,
                },
            )?;
            let receipt = CommitReceipt {
                command_id: input.command_id,
                first_cursor: Some(run_cursor),
                last_cursor: Some(attempt_cursor),
                task: Some(context.task),
                queue_item: None,
            };
            save_receipt(&transaction, &input_hash, &receipt)?;
            transaction.execute(
                "INSERT INTO blocked_run_resumes(
                    run_id,attempt_id,transcript_high_water,transcript_fingerprint,block_command_id
                 ) VALUES(?1,?2,?3,?4,?5)",
                params![
                    input.run.to_string(),
                    input.attempt.to_string(),
                    input.transcript_snapshot.high_water.map(sqlite_u64).transpose()?,
                    input.transcript_snapshot.fingerprint.as_str(),
                    input.command_id.to_string(),
                ],
            )?;
            transaction.commit()?;
            Ok(receipt)
        })
    }

    /// Admits a same-run continuation only when every attempt is durably proven not dispatched.
    ///
    /// Exact receipt replays return the original admission with `newly_admitted` false. The blocked
    /// pin is deleted only inside the admission transaction, so any failed validation rolls back.
    pub fn admit_blocked_generate(
        &self,
        input: &ResumeBlockedGenerateInput,
        operation: &ProjectOperationRef,
    ) -> Result<GenerateAdmission, StoreError> {
        self.ensure_run_exists(input.run)?;
        let _operation_use = operation.enter_run(self, input.run)?;
        let input_hash = payload_hash(
            "runtime.blocked_generate.v1",
            &(
                &input.external_payload_hash,
                input.run,
                input.attempt,
                &input.route,
                input.fence,
                &input.transcript_records,
                input.transcript_snapshot.high_water,
                &input.transcript_snapshot.fingerprint,
            ),
        )?;
        self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            super::execution::validate_operation_run(&transaction, input.run, operation.project())?;
            if let Some(receipt) = replay_receipt::<CommitReceipt>(
                &transaction,
                input.command_id,
                &input_hash,
            )? {
                let (stored_run, stored_attempt): (String, String) = transaction.query_row(
                    "SELECT run_id,attempt_id FROM generate_admissions WHERE command_id=?1",
                    [input.command_id.to_string()],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )?;
                if parse_id::<RunId>(&stored_run)? != input.run
                    || parse_id::<AttemptId>(&stored_attempt)? != input.attempt
                {
                    return Err(StoreError::CommandPayloadConflict);
                }
                let context = load_run_context(&transaction, input.run)?;
                transaction.commit()?;
                return Ok(GenerateAdmission {
                    receipt,
                    context,
                    attempt: input.attempt,
                    newly_admitted: false,
                });
            }

            let context = load_run_context(&transaction, input.run)?;
            validate_unblocked_pending_obligation(&transaction, context.task, input.fence.seat)?;
            verify_transcript_pin(
                &transaction,
                input.run,
                &input.transcript_records,
                &input.transcript_snapshot,
            )?;
            ensure_no_unsettled_effects(&transaction, input.run)?;
            let blocked: Option<(String, Option<i64>, String)> = transaction
                .query_row(
                    "SELECT attempt_id,transcript_high_water,transcript_fingerprint
                     FROM blocked_run_resumes WHERE run_id=?1",
                    [input.run.to_string()],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                )
                .optional()?;
            let Some((blocked_attempt, high_water, fingerprint)) = blocked else {
                return Err(StoreError::InvalidTransition);
            };
            let stored_high_water = high_water.map(parse_sqlite_u64).transpose()?;
            let stored_fingerprint = ContentHash::new(fingerprint)
                .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?;
            if parse_id::<AttemptId>(&blocked_attempt)? == input.attempt
                || stored_high_water != input.transcript_snapshot.high_water
                || stored_fingerprint != input.transcript_snapshot.fingerprint
            {
                return Err(StoreError::InvalidTransition);
            }
            let unsafe_attempt: bool = transaction.query_row(
                "SELECT EXISTS(SELECT 1 FROM attempts WHERE run_id=?1
                    AND provider_dispatch_certainty IS NOT 'not_dispatched')",
                [input.run.to_string()],
                |row| row.get(0),
            )?;
            if unsafe_attempt {
                return Err(StoreError::InvalidTransition);
            }
            let removed = transaction.execute(
                "DELETE FROM blocked_run_resumes WHERE run_id=?1 AND attempt_id=?2",
                params![input.run.to_string(), blocked_attempt],
            )?;
            if removed != 1 {
                return Err(StoreError::InvalidTransition);
            }
            let (receipt, admitted_context) = start_attempt_in_transaction(
                &transaction,
                input.command_id,
                input.run,
                input.attempt,
                &input.route,
                input.fence,
                &input_hash,
            )?;
            transaction.execute(
                "INSERT INTO generate_admissions(command_id,run_id,attempt_id) VALUES(?1,?2,?3)",
                params![
                    input.command_id.to_string(),
                    input.run.to_string(),
                    input.attempt.to_string(),
                ],
            )?;
            transaction.commit()?;
            Ok(GenerateAdmission {
                receipt,
                context: admitted_context,
                attempt: input.attempt,
                newly_admitted: true,
            })
        })
    }
}

fn verify_transcript_pin(
    connection: &rusqlite::Connection,
    run: RunId,
    records: &[TranscriptRecord],
    snapshot: &ContextTranscriptSnapshot,
) -> Result<(), StoreError> {
    let (current_records, current_snapshot) =
        super::context_compaction::load_transcript_source(connection, run)?;
    if current_records != records || current_snapshot != *snapshot {
        return Err(StoreError::InvalidTransition);
    }
    Ok(())
}

fn sqlite_u64(value: u64) -> Result<i64, StoreError> {
    i64::try_from(value).map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))
}

fn parse_sqlite_u64(value: i64) -> Result<u64, StoreError> {
    u64::try_from(value).map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))
}
