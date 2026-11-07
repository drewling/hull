use super::{
    Actor, AggregateId, ArtifactRef, AttemptId, CommandId, CommitReceipt, ContentHash, DomainEvent,
    Generation, Message, OwnerFence, ProjectId, RunContext, RunId, RunState, Scope, SeatId,
    SourceRevision, Store, StoreError, TaskId, Timestamp, TransactionBehavior, WakeId,
    append_event, current_human_control_revision, execution, is_unexpired, load_run_context,
    params, parse_id, payload_hash, replay_receipt, routine, save_receipt, seat_view,
};
use rusqlite::OptionalExtension;
use serde::{Deserialize, Serialize};

/// SHA-256 digest of the canonical version 1 Generate payload.
///
/// The Runtime computes the digest over the complete external payload. Store adds the operation
/// domain separator when persisting the command receipt.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct GeneratePayloadHashV1(pub ContentHash);

/// Durable result of a Generate admission. Exact command replays return the original run context
/// and receipt with `newly_admitted` false, without changing owner generation.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct GenerateAdmission {
    pub receipt: CommitReceipt,
    pub context: RunContext,
    pub attempt: AttemptId,
    pub newly_admitted: bool,
}

impl Store {
    /// Verifies that a failed run admission left no partial attempt or staged install behind.
    ///
    /// Existing uncertain effects are deliberately preserved. They remain durable startup
    /// blockers and are never rewritten as part of this rejected-admission cleanup.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::InvalidTransition`] if the rejected admission left partial run,
    /// attempt, or effect state. Database and decoding failures are returned unchanged.
    pub fn validate_rejected_run_admission(
        &self,
        project: ProjectId,
        run: RunId,
        attempt: AttemptId,
    ) -> Result<(), StoreError> {
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let other_project_run: bool = transaction.query_row(
                "SELECT EXISTS(SELECT 1 FROM runs WHERE id=?1 AND project_id<>?2)",
                params![run.to_string(), project.to_string()],
                |row| row.get(0),
            )?;
            if other_project_run {
                return Err(StoreError::InvalidTransition);
            }
            let record: Option<(String, bool)> = transaction
                .query_row(
                    "SELECT r.state,
                     EXISTS(SELECT 1 FROM attempts a WHERE a.run_id=r.id AND a.state='running')
                     FROM runs r WHERE r.id=?1 AND r.project_id=?2",
                    params![run.to_string(), project.to_string()],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?;
            let requested_attempt_exists: bool = transaction.query_row(
                "SELECT EXISTS(SELECT 1 FROM attempts WHERE run_id=?1 AND attempt_id=?2)",
                params![run.to_string(), attempt.to_string()],
                |row| row.get(0),
            )?;
            if requested_attempt_exists {
                return Err(StoreError::InvalidTransition);
            }
            if let Some((state, running_attempt)) = record {
                if matches!(
                    super::parse_run_state(&state)?,
                    hull_core::RunState::Running | hull_core::RunState::Uncertain
                ) || running_attempt
                {
                    return Err(StoreError::InvalidTransition);
                }
            } else {
                let orphaned_state: bool = transaction.query_row(
                    "SELECT EXISTS(SELECT 1 FROM attempts WHERE run_id=?1)
                     OR EXISTS(SELECT 1 FROM effects WHERE run_id=?1)",
                    [run.to_string()],
                    |row| row.get(0),
                )?;
                if orphaned_state {
                    return Err(StoreError::InvalidTransition);
                }
            }
            transaction.commit()?;
            Ok(())
        })
    }
}

/// Pinned wake input required to admit its linked work and consume the wake atomically.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct WakeGenerateAdmission {
    pub wake: WakeId,
    pub wake_revision: u64,
    pub input_revision: u64,
    pub input: ArtifactRef,
    pub expected_source_queue_item: Option<hull_core::QueueItemId>,
}

/// Optional controls persisted as part of the Generate admission transaction.
#[derive(Clone, Copy, Debug)]
pub struct GenerateSeatModelControl<'a> {
    pub selection: &'a super::SeatModelAdmission,
    pub wake: Option<&'a WakeGenerateAdmission>,
    pub initial_user_turn: Option<&'a Message>,
}

impl Store {
    /// Admits a Generate command and applies a pending seat route in the same transaction.
    ///
    /// A replay returns its original result before the selection is revalidated or changed.
    /// Callers set `selection.apply_pending` to false for a one-command route override.
    ///
    /// # Errors
    /// Returns an error when command replay conflicts, the selection revision or route pin is
    /// stale, the seat or operation is invalid, or transactional admission fails.
    #[allow(clippy::too_many_arguments, clippy::too_many_lines)]
    pub fn admit_generate_with_seat_model(
        &self,
        command_id: CommandId,
        external_payload_hash: &GeneratePayloadHashV1,
        run: RunId,
        attempt: AttemptId,
        task: TaskId,
        scope: &Scope,
        sources: Vec<SourceRevision>,
        owner: SeatId,
        holder: &str,
        expires_at: Timestamp,
        control: GenerateSeatModelControl<'_>,
    ) -> Result<GenerateAdmission, StoreError> {
        self.admit_generate_inner(
            command_id,
            external_payload_hash,
            run,
            attempt,
            task,
            scope,
            sources,
            owner,
            holder,
            expires_at,
            control.wake,
            Some(control.selection),
            control.initial_user_turn,
        )
    }

    /// Admits a seat-message turn and commits its initial transcript with the run.
    ///
    /// # Errors
    /// Returns an error if admission validation or any part of the transaction fails.
    #[allow(clippy::too_many_arguments, clippy::too_many_lines)]
    pub fn admit_seat_message_generate(
        &self,
        command_id: CommandId,
        external_payload_hash: &GeneratePayloadHashV1,
        run: RunId,
        attempt: AttemptId,
        task: TaskId,
        scope: &Scope,
        sources: Vec<SourceRevision>,
        owner: SeatId,
        holder: &str,
        expires_at: Timestamp,
        initial_user_turn: &Message,
    ) -> Result<GenerateAdmission, StoreError> {
        self.admit_generate_inner(
            command_id,
            external_payload_hash,
            run,
            attempt,
            task,
            scope,
            sources,
            owner,
            holder,
            expires_at,
            None,
            None,
            Some(initial_user_turn),
        )
    }

    /// Atomically admits a provider Generate command, pinning its source and acquiring owner
    /// generation only for the first matching command ID and versioned payload hash.
    ///
    /// `payload_hash` must be the SHA-256 digest of the canonical full external Generate payload
    /// (run, attempt, task, scope, owner, route, route source, messages, and output limit). Exact
    /// retries return the original receipt and persisted context without acquiring a lease.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::CommandPayloadConflict`] when the command ID is reused with different
    /// payload data, [`StoreError::StaleFence`] when the seat has a live lease, or a typed
    /// validation/database error when the run cannot be admitted.
    #[allow(clippy::too_many_arguments, clippy::too_many_lines)]
    pub fn admit_generate(
        &self,
        command_id: CommandId,
        external_payload_hash: &GeneratePayloadHashV1,
        run: RunId,
        attempt: AttemptId,
        task: TaskId,
        scope: &Scope,
        sources: Vec<SourceRevision>,
        owner: SeatId,
        holder: &str,
        expires_at: Timestamp,
    ) -> Result<GenerateAdmission, StoreError> {
        self.admit_generate_inner(
            command_id,
            external_payload_hash,
            run,
            attempt,
            task,
            scope,
            sources,
            owner,
            holder,
            expires_at,
            None,
            None,
            None,
        )
    }

    /// Admits generation and consumes the wake atomically with the run admission.
    ///
    /// # Errors
    /// Returns [`StoreError::OwnerBusy`] when the target seat has an active owner; the wake remains
    /// pending. Also returns an error if the wake, task input pin, project, or automatic admission
    /// state is stale or ineligible, or if the command conflicts or persistence fails.
    #[allow(clippy::too_many_arguments, clippy::too_many_lines)]
    pub fn admit_wake_generate(
        &self,
        command_id: CommandId,
        external_payload_hash: &GeneratePayloadHashV1,
        run: RunId,
        attempt: AttemptId,
        task: TaskId,
        scope: &Scope,
        sources: Vec<SourceRevision>,
        owner: SeatId,
        holder: &str,
        expires_at: Timestamp,
        held: &WakeGenerateAdmission,
    ) -> Result<GenerateAdmission, StoreError> {
        self.admit_generate_inner(
            command_id,
            external_payload_hash,
            run,
            attempt,
            task,
            scope,
            sources,
            owner,
            holder,
            expires_at,
            Some(held),
            None,
            None,
        )
    }

    #[allow(clippy::too_many_arguments, clippy::too_many_lines)]
    fn admit_generate_inner(
        &self,
        command_id: CommandId,
        external_payload_hash: &GeneratePayloadHashV1,
        run: RunId,
        attempt: AttemptId,
        task: TaskId,
        scope: &Scope,
        sources: Vec<SourceRevision>,
        owner: SeatId,
        holder: &str,
        expires_at: Timestamp,
        wake: Option<&WakeGenerateAdmission>,
        seat_model_admission: Option<&super::SeatModelAdmission>,
        initial_user_turn: Option<&Message>,
    ) -> Result<GenerateAdmission, StoreError> {
        let receipt_hash = payload_hash("runtime.generate.v1", &external_payload_hash)?;
        self.with_connection(|connection| {
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let project_text: Option<String> = transaction
            .query_row(
                "SELECT project_id FROM tasks WHERE id=?1",
                [task.to_string()],
                |row| row.get(0),
            )
            .optional()?;
        let Some(project_text) = project_text else {
            return Err(StoreError::TaskNotFound);
        };
        if parse_id::<ProjectId>(&project_text)? != scope.project() {
            return Err(StoreError::ProjectNotFound);
        }
        if let Some(receipt) = replay_receipt::<CommitReceipt>(
            &transaction,
            command_id,
            &receipt_hash,
        )? {
            let (stored_run, stored_attempt): (String, String) = transaction.query_row(
                "SELECT run_id,attempt_id FROM generate_admissions WHERE command_id=?1",
                [command_id.to_string()],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )?;
            if parse_id::<RunId>(&stored_run)? != run
                || parse_id::<AttemptId>(&stored_attempt)? != attempt
            {
                return Err(StoreError::CommandPayloadConflict);
            }
            execution::validate_run_project(&transaction, run, scope.project())?;
            let context = load_run_context(&transaction, run)?;
            transaction.commit()?;
            return Ok(GenerateAdmission {
                receipt,
                context,
                attempt,
                newly_admitted: false,
            });
        }

        if expires_at.as_utc() <= chrono::Utc::now() {
            return Err(StoreError::StaleFence);
        }

        seat_view::ensure_automatic_admission(
            &transaction,
            scope.project(),
            owner,
            Timestamp::now(),
        )?;
        let source_queue_item = super::run_state::execution_source_queue_item_id(
            &transaction,
            task,
            owner,
        )?;
        let human_control_revision =
            current_human_control_revision(&transaction, scope.project(), owner)?;
        if let Some(wake) = wake {
            seat_view::ensure_project_active(&transaction, scope.project())?;
            let wake_row: Option<(String, String, i64, String)> = transaction
                .query_row(
                    "SELECT task_id,target_seat,revision,state FROM wake_intents
                     WHERE id=?1 AND project_id=?2 AND stop_reason IS NULL
                       AND (next_attempt_at IS NULL OR next_attempt_at<=?3)",
                    params![
                        wake.wake.to_string(),
                        scope.project().to_string(),
                        Timestamp::now().as_utc().to_rfc3339(),
                    ],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
                )
                .optional()?;
            let Some((wake_task, target, revision, state)) = wake_row else {
                return Err(StoreError::WakeNotEligible);
            };
            if state != "pending"
                || parse_id::<TaskId>(&wake_task)? != task
                || parse_id::<SeatId>(&target)? != owner
                || u64::try_from(revision).map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?
                    != wake.wake_revision
                || source_queue_item != wake.expected_source_queue_item
            {
                return Err(StoreError::WakeNotEligible);
            }
            let pin: Option<(i64, String)> = transaction
                .query_row(
                    "SELECT revision,artifact_json FROM work_execution_inputs
                     WHERE task_id=?1 AND project_id=?2",
                    params![task.to_string(), scope.project().to_string()],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?;
            let Some((pin_revision, artifact_json)) = pin else {
                return Err(StoreError::WorkExecutionInputNotFound);
            };
            let artifact: ArtifactRef = serde_json::from_str(&artifact_json)?;
            if u64::try_from(pin_revision).map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?
                != wake.input_revision
                || artifact != wake.input
                || !sources.iter().any(|source| {
                    source.path == artifact.path && source.content_hash == artifact.content_hash
                })
            {
                return Err(StoreError::WorkExecutionInputChanged);
            }
        }
        let run_exists: bool = transaction.query_row(
            "SELECT EXISTS(SELECT 1 FROM runs WHERE id=?1)",
            [run.to_string()],
            |row| row.get(0),
        )?;
        if run_exists {
            return Err(StoreError::InvalidTransition);
        }

        if let Some(seat_model_admission) = seat_model_admission {
            super::seat_model::validate_admission(
                &transaction,
                scope.project(),
                owner,
                seat_model_admission,
                &sources,
            )?;
            super::seat_model::apply_pending_for_admission(
                &transaction,
                scope.project(),
                owner,
                seat_model_admission,
                command_id,
            )?;
        }

        let fence = {
            let existing_lease: Option<(i64, String)> = transaction
                .query_row(
                    "SELECT generation, expires_at FROM owner_leases WHERE seat_id=?1",
                    [owner.to_string()],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?;
            let generation = match existing_lease {
                Some((_generation, expiry)) if is_unexpired(&expiry, chrono::Utc::now()) => {
                    return Err(if wake.is_some() {
                        StoreError::OwnerBusy
                    } else {
                        StoreError::StaleFence
                    });
                }
                Some((generation, _)) => {
                    generation.checked_add(1).ok_or(StoreError::StaleFence)?
                }
                None => 1,
            };
            let generation_value =
                u64::try_from(generation).map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?;
            let fence = OwnerFence::new(
                owner,
                Generation::new(generation_value).map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
            );
            transaction.execute(
                "INSERT INTO owner_leases(seat_id,generation,holder,expires_at) VALUES(?1,?2,?3,?4) ON CONFLICT(seat_id) DO UPDATE SET generation=excluded.generation, holder=excluded.holder, expires_at=excluded.expires_at",
                params![
                    owner.to_string(),
                    generation,
                    holder,
                    expires_at.as_utc().to_rfc3339(),
                ],
            )?;
            fence
        };

        let context = RunContext::new(run, task, *scope, owner, sources);
        transaction.execute(
            "INSERT INTO runs(id,project_id,task_id,context_json,state,owner_seat,owner_generation,source_queue_item_id,human_control_revision) VALUES(?1,?2,?3,?4,'running',?5,?6,?7,?8)",
            params![
                run.to_string(),
                scope.project().to_string(),
                task.to_string(),
                serde_json::to_string(&context)?,
                owner.to_string(),
                i64::try_from(fence.generation.get()).map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
                source_queue_item.map(|item| item.to_string()),
                i64::try_from(human_control_revision).map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
            ],
        )?;
        routine::occurrence_started(&transaction, scope.project(), task, run, Timestamp::now())?;
        if let Some(wake) = wake {
            let changed = transaction.execute(
                "UPDATE wake_intents SET state='delivered', attempts=attempts+1
                 WHERE id=?1 AND project_id=?2 AND state='pending' AND revision=?3",
                params![
                    wake.wake.to_string(),
                    scope.project().to_string(),
                    i64::try_from(wake.wake_revision).map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
                ],
            )?;
            if changed != 1 {
                return Err(StoreError::WakeNotEligible);
            }
        }
        let cursor = append_event(
            &transaction,
            scope,
            AggregateId::Run(run),
            1,
            command_id,
            Actor::Seat(owner),
            DomainEvent::RunTransitioned {
                run,
                state: RunState::Running,
            },
        )?;
        let mut last_cursor = cursor;
        if let Some(message) = initial_user_turn {
            let sequence = 1_u64;
            let sequence_sql = i64::try_from(sequence)
                .map_err(|source| StoreError::caused(StoreError::LimitExceeded, source))?;
            transaction.execute(
                "INSERT INTO transcripts (run_id, sequence, attempt_id, message_json) VALUES (?1, ?2, ?3, ?4)",
                params![run.to_string(), sequence_sql, attempt.to_string(), serde_json::to_string(message)?],
            )?;
            last_cursor = append_event(
                &transaction,
                scope,
                AggregateId::Run(run),
                super::next_aggregate_version(&transaction, "run", &run.to_string())?,
                command_id,
                Actor::Seat(owner),
                DomainEvent::TranscriptCommitted {
                    run,
                    message: message.clone(),
                    sequence,
                },
            )?;
        }
        let receipt = CommitReceipt {
            command_id,
            first_cursor: Some(cursor),
            last_cursor: Some(last_cursor),
            task: Some(task),
            queue_item: None,
        };
        save_receipt(&transaction, &receipt_hash, &receipt)?;
        transaction.execute(
            "INSERT INTO generate_admissions(command_id,run_id,attempt_id) VALUES(?1,?2,?3)",
            params![command_id.to_string(), run.to_string(), attempt.to_string()],
        )?;
        transaction.commit()?;
        Ok(GenerateAdmission {
            receipt,
            context,
            attempt,
            newly_admitted: true,
        })
        })
    }
}
