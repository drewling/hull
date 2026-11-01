use super::{
    Actor, AggregateId, ArtifactRef, AttemptId, CommandId, CommitReceipt, ContentHash, DomainEvent,
    Generation, OwnerFence, ProjectId, ProjectOperationRef, RunContext, RunId, RunState, Scope,
    SeatId, SeatMessageAdmissionInput, SourceRevision, Store, StoreError, TaskId, Timestamp,
    TransactionBehavior, WakeId, append_event, current_control_revision,
    current_human_control_revision, execution, is_unexpired, load_run_context, params, parse_id,
    payload_hash, pending_queue_item_id, replay_receipt, routine, save_receipt,
    seat_message_hold_reason, seat_view, timestamp_text, validate_expected_generation,
    validate_fence, validate_project_seat, validate_unblocked_pending_obligation,
};
use rusqlite::OptionalExtension;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Serialize)]
struct RoutineAdmissionBinding<'a> {
    command_id: CommandId,
    external_payload_hash: &'a GeneratePayloadHashV1,
    run: RunId,
    attempt: AttemptId,
    task: TaskId,
    scope: &'a Scope,
    sources: &'a [SourceRevision],
    owner: SeatId,
    seat_message: Option<&'a SeatMessageAdmissionInput>,
}

fn routine_admission_input_hash(
    binding: RoutineAdmissionBinding<'_>,
) -> Result<String, StoreError> {
    Ok(payload_hash("routine_send.admission_input.v1", &binding)?
        .as_str()
        .to_owned())
}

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

/// Receipt-backed result of atomically admitting a new seat message or retaining it as held.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SeatMessageAdmission {
    Held {
        record: hull_core::HeldDeliveryRecord,
        receipt: CommitReceipt,
    },
    Admitted(GenerateAdmission),
}

/// Existing wake claim and pinned input required to admit its linked work without a new lease.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct WakeGenerateAdmission {
    pub wake: WakeId,
    pub wake_revision: u64,
    pub input_revision: u64,
    pub input: ArtifactRef,
    pub expected_source_queue_item: hull_core::QueueItemId,
    pub fence: OwnerFence,
    pub holder: String,
}

/// Optional delivery controls that must commit together with a seat-model selection.
#[derive(Clone, Copy, Debug)]
pub struct GenerateSeatModelControl<'a> {
    pub selection: &'a super::SeatModelAdmission,
    pub held: Option<&'a super::HeldGenerateAdmission>,
    pub wake: Option<&'a WakeGenerateAdmission>,
    pub seat_message: Option<&'a SeatMessageAdmissionInput>,
}

fn expect_generate_admission(
    admission: SeatMessageAdmission,
) -> Result<GenerateAdmission, StoreError> {
    match admission {
        SeatMessageAdmission::Admitted(admission) => Ok(admission),
        SeatMessageAdmission::Held { .. } => Err(StoreError::InvalidTransition),
    }
}

impl Store {
    /// Computes the canonical semantic Generate commitment Runtime freezes before admission.
    /// Renewable holder/expiry values are deliberately excluded; Store validates the current
    /// lease on first admission and exact replay returns the prior receipt without reactivation.
    ///
    /// # Errors
    /// Returns an error if the semantic input cannot be serialized into its canonical commitment.
    #[allow(clippy::too_many_arguments)]
    pub fn routine_generate_stage_binding(
        command_id: CommandId,
        external_payload_hash: &GeneratePayloadHashV1,
        run: RunId,
        attempt: AttemptId,
        task: TaskId,
        scope: &Scope,
        sources: &[SourceRevision],
        owner: SeatId,
        _holder: &str,
        _expires_at: Timestamp,
    ) -> Result<super::RoutineSendStageBinding, StoreError> {
        Ok(super::RoutineSendStageBinding {
            command_id,
            input_hash: routine_admission_input_hash(RoutineAdmissionBinding {
                command_id,
                external_payload_hash,
                run,
                attempt,
                task,
                scope,
                sources,
                owner,
                seat_message: None,
            })?,
            held_message: None,
            held_seat: None,
        })
    }

    /// Computes the canonical user-message admission commitment Runtime freezes before delivery.
    ///
    /// # Errors
    /// Returns an error if the semantic input cannot be serialized into its canonical commitment.
    #[allow(clippy::too_many_arguments)]
    pub fn routine_seat_message_stage_binding(
        command_id: CommandId,
        external_payload_hash: &GeneratePayloadHashV1,
        run: RunId,
        attempt: AttemptId,
        task: TaskId,
        scope: &Scope,
        sources: &[SourceRevision],
        owner: SeatId,
        _holder: &str,
        _expires_at: Timestamp,
        message: &SeatMessageAdmissionInput,
    ) -> Result<super::RoutineSendStageBinding, StoreError> {
        Ok(super::RoutineSendStageBinding {
            command_id,
            input_hash: routine_admission_input_hash(RoutineAdmissionBinding {
                command_id,
                external_payload_hash,
                run,
                attempt,
                task,
                scope,
                sources,
                owner,
                seat_message: Some(message),
            })?,
            held_message: Some(message.clone()),
            held_seat: Some(owner),
        })
    }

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
        operation: &ProjectOperationRef,
    ) -> Result<SeatMessageAdmission, StoreError> {
        if let Some(message) = control.seat_message
            && (message.source.actor != Actor::User || message.source.command != command_id)
        {
            return Err(StoreError::InvalidTransition);
        }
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
            control.held,
            control.wake,
            control.seat_message,
            operation,
            Some(control.selection),
            None,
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
        operation: &ProjectOperationRef,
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
            operation,
            None,
            None,
        )
        .and_then(expect_generate_admission)
    }

    /// Atomically admits a routine-bound Generate and advances its durable operation receipt.
    ///
    /// # Errors
    /// Returns an error if the operation binding conflicts, admission is stale or unauthorized,
    /// or persistence fails.
    #[allow(clippy::too_many_arguments, clippy::too_many_lines)]
    pub fn admit_generate_for_routine(
        &self,
        routine_operation_id: CommandId,
        expected_payload_hash: &str,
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
        operation: &ProjectOperationRef,
    ) -> Result<GenerateAdmission, StoreError> {
        let binding = Self::routine_generate_stage_binding(
            command_id,
            external_payload_hash,
            run,
            attempt,
            task,
            scope,
            &sources,
            owner,
            holder,
            expires_at,
        )?;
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
            operation,
            None,
            Some(super::routine_send::RoutineSendStageGuard {
                operation_id: routine_operation_id,
                payload_hash: expected_payload_hash,
                command_id,
                input_hash: &binding.input_hash,
                stage: super::RoutineSendStage::GenerateAdmitted,
                held_delivery: None,
            }),
        )
        .and_then(expect_generate_admission)
    }

    /// Admits generation under an existing wake claim and consumes the wake atomically with the
    /// run admission. The claim fence is validated and reused, never replaced by a new generation.
    ///
    /// # Errors
    /// Returns an error if the wake, claim, fence, task input pin, project, or automatic admission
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
        expires_at: Timestamp,
        held: &WakeGenerateAdmission,
        operation: &ProjectOperationRef,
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
            &held.holder,
            expires_at,
            None,
            Some(held),
            None,
            operation,
            None,
            None,
        )
        .and_then(expect_generate_admission)
    }

    /// Atomically admits a new Generate and changes one selected held item to Submitted.
    /// Runtime must verify the held artifact bytes and hash before calling this method. Store
    /// compares that verified hash with the immutable reference and performs the held-row CAS,
    /// guard validation, Generate admission, events, and receipt in one immediate transaction.
    ///
    /// # Errors
    /// Returns an error if the command conflicts with a prior receipt, held delivery or control
    /// preconditions are stale, or the database cannot atomically persist the admission.
    #[allow(clippy::too_many_arguments, clippy::too_many_lines)]
    pub fn admit_held_generate(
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
        held: &super::seat_view::HeldGenerateAdmission,
        operation: &ProjectOperationRef,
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
            operation,
            None,
            None,
        )
        .and_then(expect_generate_admission)
    }

    /// Atomically records a user message as held or admits its Generate command.
    ///
    /// # Errors
    /// Returns an error when the user sender or command identity is invalid, control state is
    /// stale, the message conflicts with an existing receipt, or persistence fails.
    #[allow(clippy::too_many_arguments)]
    pub fn admit_seat_message(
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
        message: &SeatMessageAdmissionInput,
        operation: &ProjectOperationRef,
    ) -> Result<SeatMessageAdmission, StoreError> {
        if message.source.actor != Actor::User || message.source.command != command_id {
            return Err(StoreError::InvalidTransition);
        }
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
            Some(message),
            operation,
            None,
            None,
        )
    }

    /// Atomically admits a routine-bound seat message and records its Held or Generate receipt.
    ///
    /// # Errors
    /// Returns an error if the operation binding conflicts, admission is stale or unauthorized,
    /// or persistence fails.
    #[allow(clippy::too_many_arguments, clippy::too_many_lines)]
    pub fn admit_seat_message_for_routine(
        &self,
        routine_operation_id: CommandId,
        expected_payload_hash: &str,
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
        message: &SeatMessageAdmissionInput,
        operation: &ProjectOperationRef,
    ) -> Result<SeatMessageAdmission, StoreError> {
        let binding = Self::routine_seat_message_stage_binding(
            command_id,
            external_payload_hash,
            run,
            attempt,
            task,
            scope,
            &sources,
            owner,
            holder,
            expires_at,
            message,
        )?;
        if message.source.actor != Actor::User || message.source.command != command_id {
            return Err(StoreError::InvalidTransition);
        }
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
            Some(message),
            operation,
            None,
            Some(super::routine_send::RoutineSendStageGuard {
                operation_id: routine_operation_id,
                payload_hash: expected_payload_hash,
                command_id,
                input_hash: &binding.input_hash,
                stage: super::RoutineSendStage::Held,
                held_delivery: Some(message.delivery),
            }),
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
        held: Option<&seat_view::HeldGenerateAdmission>,
        wake: Option<&WakeGenerateAdmission>,
        seat_message: Option<&SeatMessageAdmissionInput>,
        operation: &ProjectOperationRef,
        seat_model_admission: Option<&super::SeatModelAdmission>,
        routine: Option<super::routine_send::RoutineSendStageGuard<'_>>,
    ) -> Result<SeatMessageAdmission, StoreError> {
        if scope.project() != operation.project() {
            return Err(StoreError::InvalidOperationPermit);
        }
        let _operation_use = if seat_message.is_some() {
            operation.enter(self, scope.project())?
        } else {
            operation.enter_run(self, run)?
        };
        let receipt_hash = payload_hash("runtime.generate.v1", &external_payload_hash)?;
        let admission = self.with_connection(|connection| {
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let routine_stage = if let Some(guard) = routine {
            let allowed_stages: &[super::RoutineSendStage] = match guard.stage {
                super::RoutineSendStage::Held => &[
                    super::RoutineSendStage::IntentRecorded,
                    super::RoutineSendStage::Held,
                    super::RoutineSendStage::GenerateAdmitted,
                ],
                super::RoutineSendStage::GenerateAdmitted => &[
                    super::RoutineSendStage::WorkCreated,
                    super::RoutineSendStage::GenerateAdmitted,
                ],
                super::RoutineSendStage::WorkCreated
                | super::RoutineSendStage::IntentRecorded
                | super::RoutineSendStage::Retired => {
                    return Err(StoreError::InvalidRoutineSendIntent);
                }
            };
            Some(super::routine_send::validate_routine_send_stage(
                &transaction,
                scope.project(),
                guard,
                allowed_stages,
            )?)
        } else {
            None
        };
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
            if let Some(held) = held {
                super::routine_send::reconcile_routine_held_delivery(
                    &transaction,
                    held.project,
                    held.delivery,
                    &receipt,
                    super::routine_send::RoutineHeldResolution::GenerateAdmitted,
                    Some(held),
                )?;
            }
            if routine.is_some()
                && !matches!(
                    routine_stage,
                    Some(
                        super::RoutineSendStage::Held
                            | super::RoutineSendStage::GenerateAdmitted
                    )
                )
            {
                return Err(StoreError::InvalidRoutineSendIntent);
            }
            if let Some(message) = &seat_message {
                let record_json: Option<String> = transaction
                    .query_row(
                        "SELECT record_json FROM held_deliveries
                         WHERE id=?1 AND project_id=?2 AND seat_id=?3 AND source_command_id=?4",
                        params![
                            message.delivery.to_string(),
                            scope.project().to_string(),
                            owner.to_string(),
                            command_id.to_string(),
                        ],
                        |row| row.get(0),
                    )
                    .optional()?;
                if let Some(record_json) = record_json {
                    let record: hull_core::HeldDeliveryRecord =
                        serde_json::from_str(&record_json)?;
                    if record.payload != message.payload || record.source != message.source {
                        return Err(StoreError::CommandPayloadConflict);
                    }
                    transaction.commit()?;
                    return Ok(SeatMessageAdmission::Held { record, receipt });
                }
            }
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
            execution::validate_operation_run(&transaction, run, operation.project())?;
            let context = load_run_context(&transaction, run)?;
            transaction.commit()?;
            return Ok(SeatMessageAdmission::Admitted(GenerateAdmission {
                receipt,
                context,
                attempt,
                newly_admitted: false,
            }));
        }

        if routine_stage == Some(super::RoutineSendStage::GenerateAdmitted) {
            return Err(StoreError::InvalidRoutineSendIntent);
        }

        let held_record = if let Some(held) = held {
            if held.project != scope.project() || held.seat != owner {
                return Err(StoreError::SeatNotFound);
            }
            validate_project_seat(&transaction, held.project, held.seat)?;
            validate_expected_generation(
                &transaction,
                held.seat,
                held.expected_generation,
                Timestamp::now(),
            )?;
            if current_control_revision(&transaction, held.project, held.seat)?
                != held.expected_control_revision
            {
                return Err(StoreError::RevisionConflict);
            }
            let row: Option<(i64, String)> = transaction
                .query_row(
                    "SELECT revision,record_json FROM held_deliveries
                     WHERE id=?1 AND project_id=?2 AND seat_id=?3 AND disposition='held'",
                    params![
                        held.delivery.to_string(),
                        held.project.to_string(),
                        held.seat.to_string(),
                    ],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?;
            let Some((revision, record_json)) = row else {
                return Err(StoreError::HeldDeliveryNotFound);
            };
            if u64::try_from(revision).map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?
                != held.expected_delivery_revision
            {
                return Err(StoreError::RevisionConflict);
            }
            let record: hull_core::HeldDeliveryRecord = serde_json::from_str(&record_json)?;
            if record.payload != held.payload {
                return Err(StoreError::HeldDeliveryConflict);
            }
            Some(record)
        } else {
            None
        };

        if expires_at.as_utc() <= chrono::Utc::now() {
            return Err(StoreError::StaleFence);
        }

        if let Some(message) = &seat_message {
            validate_project_seat(&transaction, scope.project(), owner)?;
            if message.source.actor != Actor::User || message.source.command != command_id {
                return Err(StoreError::InvalidTransition);
            }
            if current_control_revision(&transaction, scope.project(), owner)?
                != message.expected_control_revision
            {
                return Err(StoreError::RevisionConflict);
            }
            let hold_reason = seat_message_hold_reason(
                &transaction,
                scope.project(),
                owner,
                message.expected_generation,
                Timestamp::now(),
            )?;
            if let Some(reason) = hold_reason {
                let duplicate: bool = transaction.query_row(
                    "SELECT EXISTS(SELECT 1 FROM held_deliveries WHERE id=?1)",
                    [message.delivery.to_string()],
                    |row| row.get(0),
                )?;
                if duplicate {
                    return Err(StoreError::HeldDeliveryConflict);
                }
                let reserved: bool = transaction.query_row(
                    "SELECT EXISTS(SELECT 1 FROM routine_send_operations WHERE held_delivery_id=?1)",
                    [message.delivery.to_string()],
                    |row| row.get(0),
                )?;
                if reserved && routine.is_none() {
                    return Err(StoreError::HeldDeliveryConflict);
                }
                let created_at = Timestamp::now();
                let record = hull_core::HeldDeliveryRecord {
                    id: message.delivery,
                    project: scope.project(),
                    seat: owner,
                    original_generation: message.expected_generation,
                    source: message.source,
                    payload: message.payload.clone(),
                    reason,
                    created_at,
                    control_revision: message.expected_control_revision,
                    revision: 1,
                    disposition: hull_core::HeldDeliveryDisposition::Held,
                };
                transaction.execute(
                    "INSERT INTO held_deliveries(id,project_id,seat_id,original_generation,source_command_id,created_at,control_revision,revision,disposition,record_json) VALUES(?1,?2,?3,?4,?5,?6,?7,1,'held',?8)",
                    params![
                        record.id.to_string(),
                        record.project.to_string(),
                        record.seat.to_string(),
                        record.original_generation.map(|generation| {
                            i64::try_from(generation.get()).map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))
                        }).transpose()?,
                        record.source.command.to_string(),
                        timestamp_text(created_at),
                        i64::try_from(record.control_revision)
                            .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
                        serde_json::to_string(&record)?,
                    ],
                )?;
                let held_scope = Scope::new(record.project, None, None)
                    .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?;
                let cursor = append_event(
                    &transaction,
                    &held_scope,
                    AggregateId::HeldDelivery(record.id),
                    1,
                    command_id,
                    Actor::User,
                    DomainEvent::HeldDeliveryRecorded { record: record.clone() },
                )?;
                let receipt = CommitReceipt {
                    command_id,
                    first_cursor: Some(cursor),
                    last_cursor: Some(cursor),
                    task: Some(task),
                    queue_item: None,
                };
                if let Some(guard) = routine {
                    super::save_routine_receipt(
                        &transaction,
                        &receipt_hash,
                        &receipt,
                        guard.operation_id,
                    )?;
                } else {
                    save_receipt(&transaction, &receipt_hash, &receipt)?;
                }
                if let Some(guard) = routine {
                    super::routine_send::advance_routine_send(
                        &transaction,
                        scope.project(),
                        guard,
                        super::RoutineSendStage::Held,
                        &receipt,
                    )?;
                }
                transaction.commit()?;
                return Ok(SeatMessageAdmission::Held { record, receipt });
            }
        }
        seat_view::ensure_automatic_admission(
            &transaction,
            scope.project(),
            owner,
            Timestamp::now(),
        )?;
        validate_unblocked_pending_obligation(&transaction, task, owner)?;
        let source_queue_item = pending_queue_item_id(&transaction, task, owner)?;
        let human_control_revision =
            current_human_control_revision(&transaction, scope.project(), owner)?;
        if let Some(wake) = wake {
            let wake_row: Option<(String, String, i64, String)> = transaction
                .query_row(
                    "SELECT task_id,target_seat,revision,state FROM wake_intents
                     WHERE id=?1 AND project_id=?2 AND stop_reason IS NULL",
                    params![wake.wake.to_string(), scope.project().to_string()],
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
            let claim: Option<(String, i64, String)> = transaction
                .query_row(
                    "SELECT holder,generation,expires_at FROM wake_claims
                     WHERE project_id=?1 AND wake_id=?2 AND seat_id=?3",
                    params![
                        scope.project().to_string(),
                        wake.wake.to_string(),
                        owner.to_string(),
                    ],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                )
                .optional()?;
            let Some((holder, generation, claim_expiry)) = claim else {
                return Err(StoreError::WakeNotEligible);
            };
            if holder != wake.holder
                || generation != i64::try_from(wake.fence.generation.get()).unwrap_or(i64::MAX)
                || !is_unexpired(&claim_expiry, chrono::Utc::now())
            {
                return Err(StoreError::StaleFence);
            }
            validate_fence(&transaction, wake.fence)?;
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

        let fence = if let Some(wake) = wake {
            let changed = transaction.execute(
                "UPDATE owner_leases SET expires_at=?3 WHERE seat_id=?1 AND generation=?2 AND holder=?4",
                params![
                    owner.to_string(),
                    i64::try_from(wake.fence.generation.get()).unwrap_or(i64::MAX),
                    expires_at.as_utc().to_rfc3339(),
                    wake.holder,
                ],
            )?;
            if changed != 1 {
                return Err(StoreError::StaleFence);
            }
            wake.fence
        } else {
            let existing_lease: Option<(i64, String)> = transaction
                .query_row(
                    "SELECT generation, expires_at FROM owner_leases WHERE seat_id=?1",
                    [owner.to_string()],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?;
            let generation = match existing_lease {
                Some((_generation, expiry)) if is_unexpired(&expiry, chrono::Utc::now()) => {
                    return Err(StoreError::StaleFence);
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

        let context = RunContext::new(run, task, *scope, fence, sources);
        transaction.execute(
            "INSERT INTO runs(id,project_id,task_id,context_json,state,owner_seat,owner_generation,source_queue_item_id,human_control_revision) VALUES(?1,?2,?3,?4,'running',?5,?6,?7,?8)",
            params![
                run.to_string(),
                scope.project().to_string(),
                task.to_string(),
                serde_json::to_string(&context)?,
                owner.to_string(),
                i64::try_from(fence.generation.get()).map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
                source_queue_item.to_string(),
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
        if let (Some(held), Some(mut record)) = (held.as_ref(), held_record) {
            let next_revision = held
                .expected_delivery_revision
                .checked_add(1)
                .ok_or(StoreError::MalformedRecord)?;
            let at = Timestamp::now();
            record.revision = next_revision;
            record.disposition = hull_core::HeldDeliveryDisposition::Submitted {
                new_command: command_id,
                at,
            };
            let changed = transaction.execute(
                "UPDATE held_deliveries SET revision=?2,disposition='submitted',
                 disposition_command_id=?3,disposition_at=?4,record_json=?5
                 WHERE id=?1 AND project_id=?6 AND seat_id=?7 AND revision=?8 AND disposition='held'",
                params![
                    held.delivery.to_string(),
                    i64::try_from(next_revision).map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
                    command_id.to_string(),
                    timestamp_text(at),
                    serde_json::to_string(&record)?,
                    held.project.to_string(),
                    held.seat.to_string(),
                    i64::try_from(held.expected_delivery_revision)
                        .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
                ],
            )?;
            if changed != 1 {
                return Err(StoreError::RevisionConflict);
            }
            let held_scope = Scope::new(held.project, None, None)
                .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?;
            last_cursor = append_event(
                &transaction,
                &held_scope,
                AggregateId::HeldDelivery(held.delivery),
                next_revision,
                command_id,
                held.actor,
                DomainEvent::HeldDeliverySubmitted {
                    delivery: held.delivery,
                    record_revision: next_revision,
                    command: command_id,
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
        if let Some(guard) = routine {
            super::save_routine_receipt(
                &transaction,
                &receipt_hash,
                &receipt,
                guard.operation_id,
            )?;
        } else {
            save_receipt(&transaction, &receipt_hash, &receipt)?;
        }
        if let Some(guard) = routine {
            super::routine_send::advance_routine_send(
                &transaction,
                scope.project(),
                guard,
                super::RoutineSendStage::GenerateAdmitted,
                &receipt,
            )?;
        }
        if let Some(held) = held {
            super::routine_send::reconcile_routine_held_delivery(
                &transaction,
                held.project,
                held.delivery,
                &receipt,
                super::routine_send::RoutineHeldResolution::GenerateAdmitted,
                Some(held),
            )?;
        }
        transaction.execute(
            "INSERT INTO generate_admissions(command_id,run_id,attempt_id) VALUES(?1,?2,?3)",
            params![command_id.to_string(), run.to_string(), attempt.to_string()],
        )?;
        transaction.commit()?;
        Ok(SeatMessageAdmission::Admitted(GenerateAdmission {
            receipt,
            context,
            attempt,
            newly_admitted: true,
        }))
    })?;
        if matches!(admission, SeatMessageAdmission::Admitted(_)) {
            // The durable run may already be committed. Bind before returning it to the caller so
            // complete_without_generation cannot release this operation as a held-message path.
            // If the owner was abandoned while the synchronous Store call was in flight, binding
            // fails and the abandoned permit keeps the project closed for recovery.
            operation.bind_generation(run, attempt)?;
        }
        Ok(admission)
    }
}

#[cfg(test)]
mod routine_binding_tests {
    use super::*;

    #[test]
    fn routine_generate_binding_is_stable_across_lease_renewal() {
        let project = ProjectId::new();
        let scope = Scope::new(project, None, None).unwrap();
        let command_id = CommandId::new();
        let payload_hash = GeneratePayloadHashV1(ContentHash::sha256(b"frozen Generate"));
        let run = RunId::new();
        let attempt = AttemptId::new();
        let task = TaskId::new();
        let owner = SeatId::new();
        let sources = [];
        let first_expiry =
            Timestamp::from_utc(Timestamp::now().as_utc() + chrono::Duration::minutes(1));
        let renewed_expiry =
            Timestamp::from_utc(Timestamp::now().as_utc() + chrono::Duration::minutes(5));

        let first = Store::routine_generate_stage_binding(
            command_id,
            &payload_hash,
            run,
            attempt,
            task,
            &scope,
            &sources,
            owner,
            "first-holder",
            first_expiry,
        )
        .unwrap();
        let renewed = Store::routine_generate_stage_binding(
            command_id,
            &payload_hash,
            run,
            attempt,
            task,
            &scope,
            &sources,
            owner,
            "renewed-holder",
            renewed_expiry,
        )
        .unwrap();

        assert_eq!(first, renewed);
    }
}
