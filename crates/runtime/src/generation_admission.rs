use super::{GenerateOutcome, Runtime, RuntimeError};
use crate::{
    generation_payload::{self, GenerateInnerInput},
    generation_setup::{PreparedGenerationRoutes, RoutePreparationInput},
};
use hull_core::{
    AttemptId, AttemptRouteSnapshot, AttemptState, ContentBlock, ContentHash, EventCursor, Message,
    MessageId, Role, RunState, SourceRevision,
};
use hull_store::WorkHandoffRecord;
use hull_store::{CommitReceipt, GeneratePayloadHashV1, OwnerLease, ProjectOperationRef};

fn stable_synthetic_message_id(kind: &str, identity: &str) -> MessageId {
    let name = format!("hull-runtime-system-message-v1:{kind}:{identity}");
    MessageId::from_uuid(uuid::Uuid::new_v5(
        &uuid::Uuid::NAMESPACE_URL,
        name.as_bytes(),
    ))
}

/// Builds the distinct system message carrying the durable predecessor handoff to a successor.
/// Evidence is described only as a pointer. Availability is checked before wake claim, and this
/// message does not imply the receiver has opened or completed any referenced artifact.
pub(crate) fn handoff_message(record: &WorkHandoffRecord) -> Message {
    let mut text = format!(
        "Predecessor handoff for task {}: source obligation {}, successor obligation {}. From seat {} to seat {}.\n\nSummary of predecessor outcome:\n{}\n\nNext action:\n{}\n\nSelected evidence references are pointers only; their contents are not included or guaranteed unchanged:\n",
        record.task,
        record.source,
        record.successor,
        record.from_owner,
        record.to_owner,
        record.context.summary,
        record.context.next_action,
    );
    if record.context.evidence.is_empty() {
        text.push_str("No evidence references were selected.\n");
    } else {
        for reference in &record.context.evidence {
            let media_type = reference.media_type.as_deref().unwrap_or("unspecified");
            text.push_str(&format!(
                "- {} (content hash {}, media type {})\n",
                reference.path, reference.content_hash, media_type
            ));
        }
    }
    Message::new(
        stable_synthetic_message_id(
            "handoff",
            &format!("{}:{}:{}", record.task, record.source, record.successor),
        ),
        Role::System,
        vec![ContentBlock::Text { text }],
    )
}

pub(super) enum AdmissionResult {
    Replayed(GenerateOutcome),
    Prepared(Box<PreparedGenerationAdmission>),
}

pub(super) struct PreparedGenerationAdmission {
    pub(super) input: GenerateInnerInput,
    pub(super) payload_hash: GeneratePayloadHashV1,
    pub(super) routes: PreparedGenerationRoutes,
    pub(super) route_plan: Option<Vec<(AttemptId, hull_providers::RouteId)>>,
    pub(super) admission: hull_store::GenerateAdmission,
    pub(super) lease: OwnerLease,
    pub(super) transcript_history: Vec<hull_core::Message>,
    pub(super) prior_transcript_sequence: u64,
    pub(super) operation: crate::project_operation::ProjectOperationOwner,
}

struct AdmissionState {
    admission: hull_store::GenerateAdmission,
    lease: OwnerLease,
    transcript_history: Vec<hull_core::Message>,
    prior_transcript_sequence: u64,
}

struct FirstAdmissionInput {
    payload_hash: GeneratePayloadHashV1,
    command_id: hull_core::CommandId,
    run: hull_core::RunId,
    attempt: AttemptId,
    task: hull_core::TaskId,
    scope: hull_core::Scope,
    route_source: crate::SourceRevision,
    portable_instruction_source: Option<SourceRevision>,
    owner: hull_core::SeatId,
    holder: String,
    expiry: hull_core::Timestamp,
    seat_message: Option<hull_store::SeatMessageAdmissionInput>,
    held_submission: Option<hull_store::HeldGenerateAdmission>,
    wake_admission: Option<hull_store::WakeGenerateAdmission>,
}

enum FirstAdmission {
    Held(GenerateOutcome),
    Admitted(Box<AdmissionState>),
}

pub(super) async fn prepare(
    runtime: &Runtime,
    mut input: GenerateInnerInput,
) -> Result<AdmissionResult, RuntimeError> {
    match runtime
        .portable_seat_instructions(input.scope.project(), input.owner)
        .await
    {
        Ok(Some((source, text))) => {
            let identity = format!(
                "{}:{}:{}:{}:{}",
                input.scope.project(),
                input.owner,
                input.run,
                source.path,
                source.content_hash,
            );
            input.messages.insert(
                0,
                Message::new(
                    stable_synthetic_message_id("portable-seat-instructions", &identity),
                    Role::System,
                    vec![ContentBlock::Text {
                        text: format!("Portable seat instructions ({}):\n{}", source.path, text),
                    }],
                ),
            );
            input.portable_instruction_source = Some(source);
        }
        Ok(None) => {}
        Err(error) => {
            complete_operation_without_generation(runtime, &mut input).await?;
            return Err(error);
        }
    }
    let payload_bytes = match generation_payload::encode(&input) {
        Ok(bytes) => bytes,
        Err(error) => {
            complete_operation_without_generation(runtime, &mut input).await?;
            return Err(error);
        }
    };
    let payload_bytes = if let Some(source) = input.portable_instruction_source.as_ref() {
        serde_json::to_vec(&("portable_seat_instruction_v1", payload_bytes, source))
            .map_err(RuntimeError::CommandPayloadEncodingCause)?
    } else {
        payload_bytes
    };
    let payload_hash = GeneratePayloadHashV1(ContentHash::sha256(&payload_bytes));
    let route_plan = input.route_plan.take();
    let held_submission = input.held_submission.take();
    let wake_admission = input.wake_admission.take();
    let route_registry = input.route_registry.take();

    let replay = if input.seat_message.is_none() {
        replay_existing(runtime, &input, route_plan.is_none(), payload_hash.clone()).await
    } else {
        Ok(None)
    };
    let replay = match replay {
        Ok(replay) => replay,
        Err(error) => {
            complete_operation_without_generation(runtime, &mut input).await?;
            return Err(error);
        }
    };
    if let Some(outcome) = replay {
        if let Some(operation) = input.operation {
            operation.complete_without_generation(runtime).await?;
        }
        return Ok(AdmissionResult::Replayed(outcome));
    }

    let routes = prepare_routes(
        runtime,
        &mut input,
        held_submission.as_ref(),
        route_plan.as_deref(),
        wake_admission.as_ref(),
        route_registry.as_ref(),
    )
    .await?;

    let operation = match input.operation.take() {
        Some(operation) => operation,
        None => {
            runtime
                .begin_project_operation(input.scope.project())
                .await?
        }
    };
    let operation_ref = operation.reference();

    let state_result = if input.retry_interrupted {
        prepare_retry_admission(runtime, &input, &routes, &operation_ref).await
    } else {
        match prepare_first_admission(
            runtime,
            &input,
            &routes,
            payload_hash.clone(),
            held_submission,
            wake_admission,
            operation_ref.clone(),
        )
        .await
        {
            Ok(FirstAdmission::Held(outcome)) => {
                operation.complete_without_generation(runtime).await?;
                return Ok(AdmissionResult::Replayed(outcome));
            }
            Ok(FirstAdmission::Admitted(state)) => Ok(*state),
            Err(error) => Err(error),
        }
    };
    let state = match state_result {
        Ok(state) => state,
        Err(error) => {
            operation
                .complete_rejected_run_admission(runtime, input.run, input.attempt)
                .await?;
            return Err(error);
        }
    };

    Ok(AdmissionResult::Prepared(Box::new(
        PreparedGenerationAdmission {
            input,
            payload_hash,
            routes,
            route_plan,
            admission: state.admission,
            lease: state.lease,
            transcript_history: state.transcript_history,
            prior_transcript_sequence: state.prior_transcript_sequence,
            operation,
        },
    )))
}

async fn prepare_routes(
    runtime: &Runtime,
    input: &mut GenerateInnerInput,
    held_submission: Option<&hull_store::HeldGenerateAdmission>,
    route_plan: Option<&[(AttemptId, hull_providers::RouteId)]>,
    wake_admission: Option<&hull_store::WakeGenerateAdmission>,
    route_registry: Option<&crate::RouteRegistry>,
) -> Result<PreparedGenerationRoutes, RuntimeError> {
    if let Err(error) = load_held_submission(runtime, input, held_submission).await {
        complete_operation_without_generation(runtime, input).await?;
        return Err(error);
    }
    match runtime
        .prepare_generation_routes(RoutePreparationInput {
            run: input.run,
            attempt: input.attempt,
            scope: &input.scope,
            route_id: &input.route_id,
            route_source: &input.route_source,
            route_plan,
            wake_admission,
            tool_dispatch: input.tool_dispatch,
            route_registry,
        })
        .await
    {
        Ok(routes) => Ok(routes),
        Err(error) => {
            complete_operation_without_generation(runtime, input).await?;
            Err(error)
        }
    }
}

async fn complete_operation_without_generation(
    runtime: &Runtime,
    input: &mut GenerateInnerInput,
) -> Result<(), RuntimeError> {
    if let Some(operation) = input.operation.take() {
        operation.complete_without_generation(runtime).await?;
    }
    Ok(())
}

async fn replay_existing(
    runtime: &Runtime,
    input: &GenerateInnerInput,
    check_attempt_terminal_state: bool,
    payload_hash: GeneratePayloadHashV1,
) -> Result<Option<GenerateOutcome>, RuntimeError> {
    let command_id = input.command_id;
    let admission = runtime
        .store_call(move |store| store.replay_generate(command_id, &payload_hash))
        .await?;
    let Some(admission) = admission else {
        return Ok(None);
    };

    if let Some(cursor) = admission.receipt.last_cursor {
        let attempt_state = runtime
            .attempt_terminal_state(input.scope.project(), admission.attempt, cursor)
            .await?;
        validate_replayed_terminal_state(
            runtime,
            input,
            cursor,
            attempt_state,
            check_attempt_terminal_state,
        )
        .await?;
    }

    Ok(Some(GenerateOutcome::Submitted(admission.receipt)))
}

async fn validate_replayed_terminal_state(
    runtime: &Runtime,
    input: &GenerateInnerInput,
    cursor: EventCursor,
    attempt_state: Option<AttemptState>,
    check_attempt_terminal_state: bool,
) -> Result<(), RuntimeError> {
    if check_attempt_terminal_state {
        match attempt_state {
            Some(AttemptState::Failed) => return Err(RuntimeError::PreviousRunFailed),
            Some(AttemptState::Cancelled) => {
                return Err(RuntimeError::Provider(
                    hull_providers::ProviderError::Cancelled,
                ));
            }
            Some(AttemptState::Interrupted) => {
                return Err(RuntimeError::PreviousRunUncertain);
            }
            Some(AttemptState::Running | AttemptState::Completed) | None => {}
        }
    }

    match runtime
        .run_terminal_state(input.scope.project(), input.run, cursor)
        .await?
    {
        Some(RunState::Failed) => Err(RuntimeError::PreviousRunFailed),
        Some(RunState::Cancelled) => Err(RuntimeError::Provider(
            hull_providers::ProviderError::Cancelled,
        )),
        Some(RunState::Interrupted | RunState::Uncertain) => {
            Err(RuntimeError::PreviousRunUncertain)
        }
        Some(RunState::Running | RunState::Completed) | None => Ok(()),
    }
}

async fn load_held_submission(
    runtime: &Runtime,
    input: &mut GenerateInnerInput,
    held_submission: Option<&hull_store::HeldGenerateAdmission>,
) -> Result<(), RuntimeError> {
    if let Some(held) = held_submission {
        let artifact_root = runtime.inner.artifact_root.clone();
        let payload = held.payload.clone();
        input.messages.push(
            runtime
                .blocking_call(move || {
                    crate::seat_view::load_held_delivery_message(&artifact_root, &payload)
                })
                .await?,
        );
    }
    Ok(())
}

async fn prepare_retry_admission(
    runtime: &Runtime,
    input: &GenerateInnerInput,
    routes: &PreparedGenerationRoutes,
    operation: &ProjectOperationRef,
) -> Result<AdmissionState, RuntimeError> {
    let project = input.scope.project();
    let run = input.run;
    let attempt = input.attempt;
    let snapshot = runtime
        .store_call(move |store| store.generation_retry_snapshot(project, run, attempt))
        .await?;
    let run_record = snapshot
        .run
        .as_ref()
        .ok_or(RuntimeError::StartupReconciliationRequired)?;
    if run_record.state != RunState::Interrupted
        || run_record.context.task != input.task
        || run_record.context.scope != input.scope
        || run_record.context.owner.seat != input.owner
    {
        return Err(RuntimeError::StartupReconciliationRequired);
    }

    let route_snapshot = AttemptRouteSnapshot {
        provider: routes.provider.name.clone(),
        route: routes.route.id.as_str().to_owned(),
        model: routes.route.model.clone(),
        source_revision: input.route_source.clone(),
        credential_ref: None,
    };
    let prior_attempt = snapshot
        .latest_attempt
        .as_ref()
        .ok_or(RuntimeError::StartupReconciliationRequired)?;
    if prior_attempt.route != route_snapshot {
        return Err(RuntimeError::StartupReconciliationRequired);
    }

    let (transcript_history, transcript_snapshot) = runtime
        .load_transcript_history_with_snapshot(input.run)
        .await?;
    let prior_transcript_sequence = transcript_snapshot.high_water.unwrap_or_default();
    let holder = routes.admission_holder.clone();
    let expiry = routes.expiry;
    let owner = input.owner;
    let operation = operation.clone();
    let lease = runtime
        .store_call(move |store| store.acquire_owner(owner, &holder, expiry, &operation))
        .await?;
    let admission = hull_store::GenerateAdmission {
        receipt: CommitReceipt {
            command_id: input.command_id,
            first_cursor: None,
            last_cursor: None,
            task: Some(input.task),
            queue_item: None,
        },
        context: run_record.context.clone(),
        attempt: input.attempt,
        newly_admitted: true,
    };

    Ok(AdmissionState {
        admission,
        lease,
        transcript_history,
        prior_transcript_sequence,
    })
}

async fn prepare_first_admission(
    runtime: &Runtime,
    input: &GenerateInnerInput,
    routes: &PreparedGenerationRoutes,
    payload_hash: GeneratePayloadHashV1,
    held_submission: Option<hull_store::HeldGenerateAdmission>,
    wake_admission: Option<hull_store::WakeGenerateAdmission>,
    operation: ProjectOperationRef,
) -> Result<FirstAdmission, RuntimeError> {
    let admission_input = FirstAdmissionInput {
        payload_hash,
        command_id: input.command_id,
        run: input.run,
        attempt: input.attempt,
        task: input.task,
        scope: input.scope,
        route_source: input.route_source.clone(),
        portable_instruction_source: input.portable_instruction_source.clone(),
        owner: input.owner,
        holder: routes.admission_holder.clone(),
        expiry: routes.expiry,
        seat_message: input.seat_message.clone(),
        held_submission,
        wake_admission,
    };
    let decision = runtime
        .store_call(move |store| admit_first_generate(&store, admission_input, &operation))
        .await?;

    match decision {
        hull_store::SeatMessageAdmission::Held { record, receipt } => {
            Ok(FirstAdmission::Held(GenerateOutcome::Held {
                record: Box::new(record),
                receipt,
            }))
        }
        hull_store::SeatMessageAdmission::Admitted(admission) => {
            let lease = OwnerLease {
                fence: admission.context.owner,
                expires_at: routes.expiry,
            };
            Ok(FirstAdmission::Admitted(Box::new(AdmissionState {
                admission,
                lease,
                transcript_history: Vec::new(),
                prior_transcript_sequence: 0,
            })))
        }
    }
}

fn admit_first_generate(
    store: &hull_store::Store,
    input: FirstAdmissionInput,
    operation: &ProjectOperationRef,
) -> Result<hull_store::SeatMessageAdmission, hull_store::StoreError> {
    let FirstAdmissionInput {
        payload_hash,
        command_id,
        run,
        attempt,
        task,
        scope,
        route_source,
        portable_instruction_source,
        owner,
        holder,
        expiry,
        seat_message,
        held_submission,
        wake_admission,
    } = input;
    let mut sources = vec![route_source];
    if let Some(source) = portable_instruction_source {
        sources.push(source);
    }
    if let Some(wake) = &wake_admission {
        sources.push(crate::SourceRevision::new(
            wake.input.path.clone(),
            wake.input.content_hash.clone(),
        ));
    }
    if let Some(message) = seat_message {
        return store.admit_seat_message(
            command_id,
            &payload_hash,
            run,
            attempt,
            task,
            &scope,
            sources,
            owner,
            &holder,
            expiry,
            &message,
            operation,
        );
    }

    match (held_submission, wake_admission) {
        (_, Some(wake)) => store
            .admit_wake_generate(
                command_id,
                &payload_hash,
                run,
                attempt,
                task,
                &scope,
                sources,
                owner,
                expiry,
                &wake,
                operation,
            )
            .map(hull_store::SeatMessageAdmission::Admitted),
        (Some(held), None) => store
            .admit_held_generate(
                command_id,
                &payload_hash,
                run,
                attempt,
                task,
                &scope,
                sources,
                owner,
                &holder,
                expiry,
                &held,
                operation,
            )
            .map(hull_store::SeatMessageAdmission::Admitted),
        (None, None) => store
            .admit_generate(
                command_id,
                &payload_hash,
                run,
                attempt,
                task,
                &scope,
                sources,
                owner,
                &holder,
                expiry,
                operation,
            )
            .map(hull_store::SeatMessageAdmission::Admitted),
    }
}
