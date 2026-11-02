use super::run_state::ensure_no_unsettled_effects;
use super::{
    Actor, AggregateId, AttemptAdmission, AttemptId, AttemptRouteSnapshot, AttemptState, CommandId,
    CommitReceipt, ContentHash, ContextTranscriptSnapshot, DomainEvent, GenerateAdmission,
    GeneratePayloadHashV1, OwnerFence, ProjectOperationRef, RunId, RunState, Store, StoreError,
    TransactionBehavior, TranscriptRecord, append_event, load_run_context, next_aggregate_version,
    parse_id, payload_hash, replay_receipt, save_receipt, start_attempt_in_transaction,
    validate_run_attempt_fence, validate_unblocked_pending_obligation,
};
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};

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
    /// Replays a previously admitted blocked-run continuation by stable command identity.
    ///
    /// Runtime can call this before loading mutable run/attempt state or acquiring a new owner
    /// lease. The receipt hash binds the external Generate payload and the stored run/attempt;
    /// fence and transcript pins are checked only during first admission. The external payload
    /// hash must already bind the resolved route.
    ///
    /// # Errors
    /// Returns [`StoreError::CommandPayloadConflict`] if the command is bound to another payload
    /// or operation, or a database/record error if persisted replay data is corrupt.
    pub fn replay_blocked_generate(
        &self,
        command_id: CommandId,
        external_payload_hash: &GeneratePayloadHashV1,
        requested_run: RunId,
        requested_attempt: AttemptId,
    ) -> Result<Option<GenerateAdmission>, StoreError> {
        self.with_connection(|connection| {
            let transaction = connection.unchecked_transaction()?;
            let association: Option<(String, String)> = transaction
                .query_row(
                    "SELECT run_id,attempt_id FROM generate_admissions WHERE command_id=?1",
                    [command_id.to_string()],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?;
            let Some((run, attempt)) = association else {
                let command_exists: bool = transaction.query_row(
                    "SELECT EXISTS(SELECT 1 FROM receipts WHERE command_id=?1)",
                    [command_id.to_string()],
                    |row| row.get(0),
                )?;
                return if command_exists {
                    Err(StoreError::CommandPayloadConflict)
                } else {
                    Ok(None)
                };
            };
            let run = parse_id::<RunId>(&run)?;
            let attempt = parse_id::<AttemptId>(&attempt)?;
            if run != requested_run || attempt != requested_attempt {
                return Err(StoreError::CommandPayloadConflict);
            }
            let route_json: String = transaction.query_row(
                "SELECT route_json FROM attempts WHERE run_id=?1 AND attempt_id=?2",
                params![run.to_string(), attempt.to_string()],
                |row| row.get(0),
            )?;
            let route: AttemptRouteSnapshot = serde_json::from_str(&route_json)?;
            let context = load_run_context(&transaction, run)?;
            let input_hash = payload_hash(
                "runtime.blocked_generate.v1",
                &(
                    external_payload_hash,
                    requested_run,
                    requested_attempt,
                    route,
                    &context.sources,
                ),
            )?;
            let Some(receipt) =
                replay_receipt::<CommitReceipt>(&transaction, command_id, &input_hash)?
            else {
                return Err(StoreError::InvalidTransition);
            };
            transaction.commit()?;
            Ok(Some(GenerateAdmission {
                receipt,
                context,
                attempt,
                newly_admitted: false,
            }))
        })
    }

    /// Reads whether a durable blocked run is eligible for a safe same-run continuation.
    ///
    /// This is an advisory snapshot for Runtime and UI presentation. Admission repeats the
    /// certainty check atomically and remains authoritative.
    ///
    /// # Errors
    /// Returns an error if the marker, certainty data, or transaction cannot be read safely.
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
            let (has_unknown, may_have_dispatched, has_unsettled_effect): (bool, bool, bool) =
                transaction.query_row(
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
        operation: &ProjectOperationRef,
    ) -> Result<CommitReceipt, StoreError> {
        self.ensure_run_exists(run)?;
        let _operation_use = operation.enter_run(self, run)?;
        let input_hash = payload_hash("provider_dispatch_possible.v1", &(run, attempt, fence))?;
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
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
    ///
    /// # Errors
    /// Returns an error if the run is not owned and running, the transcript pin changed, effects
    /// remain unsettled, or the transaction cannot be committed.
    #[allow(
        clippy::too_many_lines,
        reason = "Run interruption, transcript pinning, events, receipt, and marker must commit atomically."
    )]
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
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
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
                    state: RunState::Blocked,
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
                    input
                        .transcript_snapshot
                        .high_water
                        .map(sqlite_u64)
                        .transpose()?,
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
    ///
    /// # Errors
    /// Returns an error if any attempt may have dispatched, the transcript or owner fence changed,
    /// unsettled effects remain, or the atomic admission cannot be committed.
    #[allow(
        clippy::too_many_lines,
        reason = "Safety checks, blocked-pin removal, and attempt admission share one transaction."
    )]
    pub fn admit_blocked_generate(
        &self,
        input: &ResumeBlockedGenerateInput,
        operation: &ProjectOperationRef,
    ) -> Result<GenerateAdmission, StoreError> {
        self.ensure_run_exists(input.run)?;
        let _operation_use = operation.enter_run(self, input.run)?;
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            super::execution::validate_operation_run(&transaction, input.run, operation.project())?;
            let context = load_run_context(&transaction, input.run)?;
            let input_hash = payload_hash(
                "runtime.blocked_generate.v1",
                &(
                    &input.external_payload_hash,
                    input.run,
                    input.attempt,
                    &input.route,
                    &context.sources,
                ),
            )?;
            if let Some(receipt) =
                replay_receipt::<CommitReceipt>(&transaction, input.command_id, &input_hash)?
            {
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
                transaction.commit()?;
                return Ok(GenerateAdmission {
                    receipt,
                    context,
                    attempt: input.attempt,
                    newly_admitted: false,
                });
            }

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
                AttemptAdmission {
                    fence: input.fence,
                    initial_dispatch_certainty: Some("not_dispatched"),
                },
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

#[cfg(test)]
mod tests {
    use super::{
        BlockInterruptedRunInput, BlockedRunResumeEligibility, BlockedRunResumeUnavailableReason,
        GeneratePayloadHashV1, ResumeBlockedGenerateInput, Store, StoreError,
    };
    use crate::ProjectOperationPermit;
    use hull_core::{
        AttemptId, AttemptRouteSnapshot, AttemptState, CommandId, ContentHash, OwnerFence,
        ProjectId, ProjectRelativePath, QueueItemId, RunContext, RunId, RunState, Scope, SeatId,
        SourceRevision, TaskId, Timestamp,
    };
    use rusqlite::params;
    use tempfile::TempDir;

    struct RunningRun {
        directory: TempDir,
        operation: ProjectOperationPermit,
        store: Store,
        seat: SeatId,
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
        let operation = store.begin_project_operation(project).unwrap();
        let operation_ref = operation.as_ref();
        let fence = store
            .acquire_owner(
                seat,
                "blocked-run-safety-test",
                Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(5)),
                &operation_ref,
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
                &operation_ref,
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
                    &operation_ref,
                )
                .unwrap();
        } else {
            store
                .start_attempt(
                    command_id,
                    run,
                    attempt,
                    route.clone(),
                    fence,
                    &operation_ref,
                )
                .unwrap();
        }
        RunningRun {
            directory,
            operation,
            store,
            seat,
            run,
            attempt,
            fence,
            route,
            start_command: command_id,
        }
    }

    fn block(running: &RunningRun) {
        let operation = running.operation.as_ref();
        running
            .store
            .block_interrupted_run(&block_input(running), &operation)
            .unwrap();
    }

    fn block_input(running: &RunningRun) -> BlockInterruptedRunInput {
        let (transcript_records, transcript_snapshot) = running
            .store
            .context_transcripts_with_snapshot(running.run)
            .unwrap();
        BlockInterruptedRunInput {
            command_id: CommandId::new(),
            run: running.run,
            attempt: running.attempt,
            fence: running.fence,
            transcript_records,
            transcript_snapshot,
        }
    }

    fn interrupt_for_retry(running: &RunningRun) {
        let operation = running.operation.as_ref();
        running
            .store
            .transition_attempt(
                CommandId::new(),
                running.run,
                running.attempt,
                AttemptState::Interrupted,
                running.fence,
                &operation,
            )
            .unwrap();
        running
            .store
            .transition_run(
                CommandId::new(),
                running.run,
                RunState::Interrupted,
                running.fence,
                &operation,
            )
            .unwrap();
    }

    #[test]
    fn attempt_receipts_replay_only_in_their_own_protocol() {
        for tracked in [false, true] {
            let running = running_run(tracked);
            let operation = running.operation.as_ref();
            let replay = if tracked {
                running.store.start_attempt_with_dispatch_tracking(
                    running.start_command,
                    running.run,
                    running.attempt,
                    running.route.clone(),
                    running.fence,
                    &operation,
                )
            } else {
                running.store.start_attempt(
                    running.start_command,
                    running.run,
                    running.attempt,
                    running.route.clone(),
                    running.fence,
                    &operation,
                )
            }
            .unwrap();
            let exact_replay = if tracked {
                running.store.start_attempt_with_dispatch_tracking(
                    running.start_command,
                    running.run,
                    running.attempt,
                    running.route.clone(),
                    running.fence,
                    &operation,
                )
            } else {
                running.store.start_attempt(
                    running.start_command,
                    running.run,
                    running.attempt,
                    running.route.clone(),
                    running.fence,
                    &operation,
                )
            }
            .unwrap();
            assert_eq!(exact_replay, replay);
            let cross_mode = if tracked {
                running.store.start_attempt(
                    running.start_command,
                    running.run,
                    running.attempt,
                    running.route.clone(),
                    running.fence,
                    &operation,
                )
            } else {
                running.store.start_attempt_with_dispatch_tracking(
                    running.start_command,
                    running.run,
                    running.attempt,
                    running.route.clone(),
                    running.fence,
                    &operation,
                )
            };
            assert!(matches!(
                cross_mode,
                Err(StoreError::CommandPayloadConflict)
            ));
        }
    }

    #[test]
    fn interrupted_generate_receipts_replay_only_in_their_own_protocol() {
        for tracked in [false, true] {
            let running = running_run(false);
            interrupt_for_retry(&running);
            let operation = running.operation.as_ref();
            let command_id = CommandId::new();
            let attempt = AttemptId::new();
            let payload = GeneratePayloadHashV1(ContentHash::sha256(b"same Generate payload"));
            let admit = || {
                if tracked {
                    running
                        .store
                        .admit_interrupted_generate_with_dispatch_tracking(
                            command_id,
                            &payload,
                            running.run,
                            attempt,
                            &running.route,
                            running.fence,
                            &operation,
                        )
                } else {
                    running.store.admit_interrupted_generate(
                        command_id,
                        &payload,
                        running.run,
                        attempt,
                        &running.route,
                        running.fence,
                        &operation,
                    )
                }
            };
            let first = admit().unwrap();
            assert_eq!(admit().unwrap(), first);

            let exact_replay = if tracked {
                running
                    .store
                    .replay_generate_with_dispatch_tracking(command_id, &payload)
            } else {
                running.store.replay_generate(command_id, &payload)
            };
            assert_eq!(exact_replay.unwrap().unwrap().receipt, first);

            let cross_mode_replay = if tracked {
                running.store.replay_generate(command_id, &payload)
            } else {
                running
                    .store
                    .replay_generate_with_dispatch_tracking(command_id, &payload)
            };
            assert!(matches!(
                cross_mode_replay,
                Err(StoreError::CommandPayloadConflict)
            ));

            let cross_mode_admission = if tracked {
                running.store.admit_interrupted_generate(
                    command_id,
                    &payload,
                    running.run,
                    attempt,
                    &running.route,
                    running.fence,
                    &operation,
                )
            } else {
                running
                    .store
                    .admit_interrupted_generate_with_dispatch_tracking(
                        command_id,
                        &payload,
                        running.run,
                        attempt,
                        &running.route,
                        running.fence,
                        &operation,
                    )
            };
            assert!(matches!(
                cross_mode_admission,
                Err(StoreError::CommandPayloadConflict)
            ));
        }
    }

    fn replay_after_dispatch(
        running: &RunningRun,
        input: &ResumeBlockedGenerateInput,
        attempt: AttemptId,
    ) {
        let operation = running.operation.as_ref();
        running
            .store
            .mark_provider_dispatch_possible(
                CommandId::new(),
                running.run,
                attempt,
                running.fence,
                &operation,
            )
            .unwrap();
        let receipt_replay = running
            .store
            .replay_blocked_generate(
                input.command_id,
                &input.external_payload_hash,
                input.run,
                input.attempt,
            )
            .unwrap()
            .unwrap();
        assert!(!receipt_replay.newly_admitted);
        assert_eq!(receipt_replay.attempt, attempt);
        let mut replay_input = input.clone();
        replay_input.fence = OwnerFence::new(
            running.fence.seat,
            hull_core::Generation::new(running.fence.generation.get() + 1).unwrap(),
        );
        replay_input.transcript_snapshot.fingerprint = ContentHash::sha256(b"later snapshot");
        let replay = running
            .store
            .admit_blocked_generate(&replay_input, &operation)
            .unwrap();
        assert!(!replay.newly_admitted);
        let (records, snapshot) = running
            .store
            .context_transcripts_with_snapshot(running.run)
            .unwrap();
        running
            .store
            .block_interrupted_run(
                &BlockInterruptedRunInput {
                    command_id: CommandId::new(),
                    run: running.run,
                    attempt,
                    fence: running.fence,
                    transcript_records: records,
                    transcript_snapshot: snapshot,
                },
                &operation,
            )
            .unwrap();
        assert_eq!(
            running
                .store
                .blocked_run_resume_status(running.run)
                .unwrap()
                .unwrap()
                .eligibility,
            BlockedRunResumeEligibility::Unavailable {
                reasons: vec![BlockedRunResumeUnavailableReason::ProviderMayHaveDispatched]
            }
        );
        let mut unsafe_input = input.clone();
        unsafe_input.command_id = CommandId::new();
        unsafe_input.attempt = AttemptId::new();
        assert!(matches!(
            running
                .store
                .admit_blocked_generate(&unsafe_input, &operation),
            Err(StoreError::InvalidTransition)
        ));
    }

    #[test]
    fn generic_attempt_stays_unknown_and_blocked_marker_rejects_legacy_insert() {
        let running = running_run(false);
        block(&running);
        let status = running
            .store
            .blocked_run_resume_status(running.run)
            .unwrap()
            .unwrap();
        assert_eq!(
            status.eligibility,
            BlockedRunResumeEligibility::Unavailable {
                reasons: vec![BlockedRunResumeUnavailableReason::DispatchCertaintyUnknown]
            }
        );

        // This is the INSERT shape used by pre-tracking generic retry code. It must be rejected
        // even if a caller bypasses the new Rust-side blocked-run guard.
        running
            .store
            .with_connection(|connection| {
                let result = connection.execute(
                    "INSERT INTO attempts(run_id,attempt_id,state,route_json,owner_seat,owner_generation)
                     VALUES(?1,?2,'running','{}',?3,?4)",
                    params![
                        running.run.to_string(),
                        AttemptId::new().to_string(),
                        running.seat.to_string(),
                        i64::try_from(running.fence.generation.get()).unwrap(),
                    ],
                );
                assert!(result.is_err());
                Ok(())
            })
            .unwrap();
    }

    #[test]
    fn migrated_attempt_certainty_stays_unknown_after_reopen() {
        let running = running_run(false);
        let database = running.directory.path().join("hull.sqlite3");
        let RunningRun {
            directory: _directory,
            operation,
            store,
            run,
            attempt,
            ..
        } = running;
        drop(operation);
        drop(store);
        let legacy = rusqlite::Connection::open(&database).unwrap();
        legacy
            .execute_batch(
                "DROP INDEX IF EXISTS one_prepared_patch_mutation_round_per_project; ALTER TABLE project_mutation_snapshots DROP COLUMN patch_new_snapshot; ALTER TABLE project_mutation_snapshots DROP COLUMN patch_after_hash; ALTER TABLE project_mutation_snapshots DROP COLUMN patch_after_exists; ALTER TABLE project_mutation_snapshots DROP COLUMN patch_before_bytes; ALTER TABLE project_mutation_rounds DROP COLUMN patch_member_count; ALTER TABLE project_mutation_rounds DROP COLUMN patch_state;
                 DROP TRIGGER IF EXISTS blocked_run_resumes_reject_generic_attempts;
                 DROP TABLE IF EXISTS blocked_run_resumes;
                 DROP TABLE IF EXISTS user_behavior_cursors;
                 ALTER TABLE seats DROP COLUMN working_directory_path;
                 ALTER TABLE seats DROP COLUMN working_directory_revision;
                 ALTER TABLE attempts DROP COLUMN provider_dispatch_certainty;
                 ALTER TABLE wake_intents DROP COLUMN continuation_context;
                 PRAGMA user_version=42;",
            )
            .unwrap();
        drop(legacy);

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
    fn blocked_marker_insert_failure_rolls_back_run_and_attempt_transitions() {
        let running = running_run(true);
        running
            .store
            .with_connection(|connection| {
                connection.execute_batch(
                    "CREATE TRIGGER reject_block_marker_for_test
                     BEFORE INSERT ON blocked_run_resumes
                     BEGIN SELECT RAISE(ABORT, 'fixture marker rejection'); END;",
                )?;
                Ok(())
            })
            .unwrap();
        let operation = running.operation.as_ref();
        assert!(
            running
                .store
                .block_interrupted_run(&block_input(&running), &operation)
                .is_err()
        );
        running
            .store
            .with_connection(|connection| {
                let run_state: String = connection.query_row(
                    "SELECT state FROM runs WHERE id=?1",
                    [running.run.to_string()],
                    |row| row.get(0),
                )?;
                let attempt_state: String = connection.query_row(
                    "SELECT state FROM attempts WHERE run_id=?1 AND attempt_id=?2",
                    params![running.run.to_string(), running.attempt.to_string()],
                    |row| row.get(0),
                )?;
                assert_eq!(run_state, "running");
                assert_eq!(attempt_state, "running");
                Ok(())
            })
            .unwrap();
    }

    #[test]
    fn tracked_replay_cannot_clear_dispatch_certainty() {
        let running = running_run(true);
        let operation = running.operation.as_ref();
        running
            .store
            .mark_provider_dispatch_possible(
                CommandId::new(),
                running.run,
                running.attempt,
                running.fence,
                &operation,
            )
            .unwrap();
        block(&running);
        running
            .store
            .start_attempt_with_dispatch_tracking(
                running.start_command,
                running.run,
                running.attempt,
                running.route.clone(),
                running.fence,
                &operation,
            )
            .unwrap();
        let status = running
            .store
            .blocked_run_resume_status(running.run)
            .unwrap()
            .unwrap();
        assert_eq!(
            status.eligibility,
            BlockedRunResumeEligibility::Unavailable {
                reasons: vec![BlockedRunResumeUnavailableReason::ProviderMayHaveDispatched]
            }
        );
    }

    #[test]
    fn generic_admission_cannot_supersede_running_safe_continuation() {
        let running = running_run(true);
        block(&running);
        let operation = running.operation.as_ref();
        let (transcript_records, transcript_snapshot) = running
            .store
            .context_transcripts_with_snapshot(running.run)
            .unwrap();
        let payload_hash = GeneratePayloadHashV1(ContentHash::sha256(b"generate"));
        running
            .store
            .admit_blocked_generate(
                &ResumeBlockedGenerateInput {
                    command_id: CommandId::new(),
                    external_payload_hash: payload_hash.clone(),
                    run: running.run,
                    attempt: AttemptId::new(),
                    route: running.route.clone(),
                    fence: running.fence,
                    transcript_records,
                    transcript_snapshot,
                },
                &operation,
            )
            .unwrap();

        assert!(matches!(
            running.store.admit_interrupted_generate(
                CommandId::new(),
                &payload_hash,
                running.run,
                AttemptId::new(),
                &running.route,
                running.fence,
                &operation,
            ),
            Err(StoreError::InvalidTransition)
        ));
    }

    #[test]
    fn tracked_continuation_replay_preserves_marker_and_authorized_admission_removes_it() {
        let running = running_run(true);
        block(&running);
        let operation = running.operation.as_ref();
        let (transcript_records, transcript_snapshot) = running
            .store
            .context_transcripts_with_snapshot(running.run)
            .unwrap();
        let command_id = CommandId::new();
        let input = ResumeBlockedGenerateInput {
            command_id,
            external_payload_hash: GeneratePayloadHashV1(ContentHash::sha256(b"generate")),
            run: running.run,
            attempt: AttemptId::new(),
            route: running.route.clone(),
            fence: running.fence,
            transcript_records,
            transcript_snapshot,
        };
        let generic_retry = running.store.admit_interrupted_generate(
            CommandId::new(),
            &input.external_payload_hash,
            input.run,
            input.attempt,
            &input.route,
            input.fence,
            &operation,
        );
        assert!(generic_retry.is_err());

        let mut invalid_input = input.clone();
        invalid_input.transcript_snapshot.fingerprint = ContentHash::sha256(b"changed");
        assert!(
            running
                .store
                .admit_blocked_generate(&invalid_input, &operation)
                .is_err()
        );
        assert_eq!(
            running
                .store
                .blocked_run_resume_status(running.run)
                .unwrap()
                .unwrap()
                .eligibility,
            BlockedRunResumeEligibility::Safe
        );

        let admitted = running
            .store
            .admit_blocked_generate(&input, &operation)
            .unwrap();
        assert!(admitted.newly_admitted);
        assert!(
            running
                .store
                .blocked_run_resume_status(running.run)
                .unwrap()
                .is_none()
        );
        let replay = running
            .store
            .admit_blocked_generate(&input, &operation)
            .unwrap();
        assert!(!replay.newly_admitted);
        let early_replay = running
            .store
            .replay_blocked_generate(
                command_id,
                &input.external_payload_hash,
                input.run,
                input.attempt,
            )
            .unwrap()
            .unwrap();
        assert!(!early_replay.newly_admitted);
        assert_eq!(early_replay.receipt, admitted.receipt);
        assert_eq!(early_replay.context, admitted.context);
        assert_eq!(early_replay.attempt, admitted.attempt);
        assert!(matches!(
            running.store.replay_blocked_generate(
                command_id,
                &input.external_payload_hash,
                input.run,
                AttemptId::new(),
            ),
            Err(StoreError::CommandPayloadConflict)
        ));
        let changed_hash = GeneratePayloadHashV1(ContentHash::sha256(b"different payload"));
        assert!(matches!(
            running.store.replay_blocked_generate(
                command_id,
                &changed_hash,
                input.run,
                input.attempt,
            ),
            Err(StoreError::CommandPayloadConflict)
        ));

        replay_after_dispatch(&running, &input, admitted.attempt);
    }

    #[test]
    fn blocked_generate_receipt_rejects_changed_persisted_source_or_route_pin() {
        for change_source_pin in [true, false] {
            let running = running_run(true);
            block(&running);
            let operation = running.operation.as_ref();
            let (transcript_records, transcript_snapshot) = running
                .store
                .context_transcripts_with_snapshot(running.run)
                .unwrap();
            let command_id = CommandId::new();
            let external_payload_hash =
                GeneratePayloadHashV1(ContentHash::sha256(b"same caller payload"));
            let input = ResumeBlockedGenerateInput {
                command_id,
                external_payload_hash: external_payload_hash.clone(),
                run: running.run,
                attempt: AttemptId::new(),
                route: running.route.clone(),
                fence: running.fence,
                transcript_records,
                transcript_snapshot,
            };
            running
                .store
                .admit_blocked_generate(&input, &operation)
                .unwrap();

            running
                .store
                .with_connection(|connection| {
                    if change_source_pin {
                        let context_json: String = connection.query_row(
                            "SELECT context_json FROM runs WHERE id=?1",
                            [running.run.to_string()],
                            |row| row.get(0),
                        )?;
                        let mut context: RunContext = serde_json::from_str(&context_json)?;
                        context.sources[0].content_hash =
                            ContentHash::sha256(b"changed durable source pin");
                        connection.execute(
                            "UPDATE runs SET context_json=?2 WHERE id=?1",
                            params![running.run.to_string(), serde_json::to_string(&context)?],
                        )?;
                    } else {
                        let route_json: String = connection.query_row(
                            "SELECT route_json FROM attempts WHERE run_id=?1 AND attempt_id=?2",
                            params![running.run.to_string(), input.attempt.to_string()],
                            |row| row.get(0),
                        )?;
                        let mut route: AttemptRouteSnapshot = serde_json::from_str(&route_json)?;
                        route.model.push_str("-changed");
                        connection.execute(
                            "UPDATE attempts SET route_json=?3 WHERE run_id=?1 AND attempt_id=?2",
                            params![
                                running.run.to_string(),
                                input.attempt.to_string(),
                                serde_json::to_string(&route)?,
                            ],
                        )?;
                    }
                    Ok(())
                })
                .unwrap();

            assert!(matches!(
                running.store.replay_blocked_generate(
                    command_id,
                    &external_payload_hash,
                    running.run,
                    input.attempt,
                ),
                Err(StoreError::CommandPayloadConflict)
            ));
        }
    }
}
