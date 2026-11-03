use super::{GenerateOutcome, Runtime, RuntimeError};
use crate::{
    generation_payload::{self, GenerateInnerInput},
    generation_setup::{PreparedGenerationRoutes, RoutePreparationInput},
};
use hull_core::{
    AttemptId, AttemptRouteSnapshot, AttemptState, ContentBlock, ContentHash, EventCursor, Message,
    MessageId, Role, RunContext, RunState, SourceRevision,
};
use hull_store::{CommitReceipt, GeneratePayloadHashV1, OwnerLease, ProjectOperationRef};

fn stable_synthetic_message_id(kind: &str, identity: &str) -> MessageId {
    let name = format!("hull-runtime-system-message-v1:{kind}:{identity}");
    MessageId::from_uuid(uuid::Uuid::new_v5(
        &uuid::Uuid::NAMESPACE_URL,
        name.as_bytes(),
    ))
}

fn portable_instruction_source_is_pinned(source: &SourceRevision, context: &RunContext) -> bool {
    let mut same_path = context
        .sources
        .iter()
        .filter(|pinned| pinned.path == source.path);
    matches!((same_path.next(), same_path.next()), (Some(pinned), None) if pinned == source)
}

pub(super) enum AdmissionResult {
    Replayed(GenerateOutcome),
    Prepared(Box<PreparedGenerationAdmission>),
}

pub(super) struct PreparedGenerationAdmission {
    pub(super) input: GenerateInnerInput,
    pub(super) payload_hash: GeneratePayloadHashV1,
    pub(super) routes: PreparedGenerationRoutes,
    pub(super) admission: hull_store::GenerateAdmission,
    pub(super) lease: OwnerLease,
    pub(super) transcript_history: Vec<hull_core::Message>,
    pub(super) prior_chat_history: Vec<hull_core::Message>,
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
    seat_model_admission: Option<hull_store::SeatModelAdmission>,
}

enum FirstAdmission {
    Held(GenerateOutcome),
    Admitted(Box<AdmissionState>),
}

async fn add_portable_instructions(
    runtime: &Runtime,
    input: &mut GenerateInnerInput,
) -> Result<(), RuntimeError> {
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
            Ok(())
        }
        Ok(None) => Ok(()),
        Err(error) => {
            complete_operation_without_generation(runtime, input).await?;
            Err(error)
        }
    }
}

fn encode_generation_payload(input: &GenerateInnerInput) -> Result<Vec<u8>, RuntimeError> {
    let bytes = generation_payload::encode(input)?;
    match input.portable_instruction_source.as_ref() {
        Some(source) => serde_json::to_vec(&("portable_seat_instruction_v1", bytes, source))
            .map_err(RuntimeError::CommandPayloadEncodingCause),
        None => Ok(bytes),
    }
}

pub(super) const MAX_STALE_SELECTION_RETRIES: usize = 2;

#[allow(clippy::too_many_lines)]
pub(super) async fn prepare(
    runtime: &Runtime,
    mut input: GenerateInnerInput,
) -> Result<AdmissionResult, RuntimeError> {
    let authored_effort = input.effort;
    let authored_max_output_tokens = input.max_output_tokens;
    let payload_bytes = match encode_generation_payload(&input) {
        Ok(bytes) => bytes,
        Err(error) => {
            complete_operation_without_generation(runtime, &mut input).await?;
            return Err(error);
        }
    };
    let payload_hash = GeneratePayloadHashV1(ContentHash::sha256(&payload_bytes));
    let route_plan = input.route_plan.take();
    let held_submission = input.held_submission.take();
    let wake_admission = input.wake_admission.take();
    let mut route_registry = input.route_registry.take();

    let replay = if input.safe_blocked_resume {
        replay_blocked_existing(runtime, &input, payload_hash.clone()).await
    } else if input.seat_message.is_none() {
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

    if !input.safe_blocked_resume {
        let blocked = match runtime.blocked_run_resume_status(input.run).await {
            Ok(status) => status.is_some(),
            Err(error) => {
                complete_operation_without_generation(runtime, &mut input).await?;
                return Err(error);
            }
        };
        if blocked {
            complete_operation_without_generation(runtime, &mut input).await?;
            return Err(RuntimeError::BlockedRunRequiresSafeResume);
        }
    }

    add_portable_instructions(runtime, &mut input).await?;

    if input.use_seat_model_selection
        && input.seat_model_admission.is_none()
        && let Err(error) =
            prepare_seat_model_selection(runtime, &mut input, &mut route_registry).await
    {
        complete_operation_without_generation(runtime, &mut input).await?;
        return Err(error);
    }
    if input.use_seat_model_selection && input.seat_model_admission.is_some() {
        apply_selected_route_request_defaults(&mut input, route_registry.as_ref());
    }

    let mut routes = match prepare_routes(
        runtime,
        &mut input,
        held_submission.as_ref(),
        route_plan.as_deref(),
        wake_admission.as_ref(),
        route_registry.as_ref(),
    )
    .await
    {
        Ok(routes) => routes,
        Err(error) => {
            complete_operation_without_generation(runtime, &mut input).await?;
            return Err(error);
        }
    };

    let operation = match input.operation.take() {
        Some(operation) => operation,
        None => {
            runtime
                .begin_project_operation(input.scope.project())
                .await?
        }
    };
    let operation_ref = operation.reference();

    let prior_chat_history =
        if input.safe_blocked_resume || input.retry_interrupted || input.decision_retry.is_some() {
            Vec::new()
        } else {
            match runtime
                .load_completed_chat_history(input.scope.project(), input.owner, input.task)
                .await
            {
                Ok(history) => history,
                Err(error) => {
                    complete_operation_without_generation(runtime, &mut input).await?;
                    return Err(error);
                }
            }
        };

    let state_result = if input.safe_blocked_resume {
        prepare_blocked_resume_admission(
            runtime,
            &input,
            &routes,
            payload_hash.clone(),
            &operation_ref,
        )
        .await
    } else if input.retry_interrupted {
        prepare_retry_admission(runtime, &input, &routes, &operation_ref).await
    } else if input.use_seat_model_selection {
        match prepare_selected_first_admission_with_retry(
            runtime,
            &mut input,
            &mut routes,
            payload_hash.clone(),
            held_submission,
            wake_admission,
            route_plan.as_deref(),
            &operation_ref,
            authored_effort,
            authored_max_output_tokens,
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
            admission: state.admission,
            lease: state.lease,
            transcript_history: state.transcript_history,
            prior_chat_history,
            prior_transcript_sequence: state.prior_transcript_sequence,
            operation,
        },
    )))
}

async fn prepare_blocked_resume_admission(
    runtime: &Runtime,
    input: &GenerateInnerInput,
    routes: &PreparedGenerationRoutes,
    payload_hash: GeneratePayloadHashV1,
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
    if run_record.context.task != input.task
        || run_record.context.scope != input.scope
        || run_record.context.owner.seat != input.owner
    {
        return Err(RuntimeError::StartupReconciliationRequired);
    }
    if let Some(source) = input.portable_instruction_source.as_ref()
        && !portable_instruction_source_is_pinned(source, &run_record.context)
    {
        return Err(RuntimeError::ContextSourceUnavailable);
    }

    let route = AttemptRouteSnapshot {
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
    if prior_attempt.route != route {
        return Err(RuntimeError::StartupReconciliationRequired);
    }

    let (transcript_records, transcript_snapshot) = runtime
        .store_call(move |store| store.context_transcripts_with_snapshot(run))
        .await?;
    let transcript_history = runtime
        .load_transcript_records(transcript_records.clone())
        .await?;
    let prior_transcript_sequence = transcript_snapshot.high_water.unwrap_or_default();
    let holder = routes.admission_holder.clone();
    let expiry = routes.expiry;
    let owner = input.owner;
    let operation_ref = operation.clone();
    let lease = runtime
        .store_call(move |store| store.acquire_owner(owner, &holder, expiry, &operation_ref))
        .await?;

    let resume_input = hull_store::ResumeBlockedGenerateInput {
        command_id: input.command_id,
        external_payload_hash: payload_hash,
        run,
        attempt,
        route,
        fence: lease.fence,
        transcript_records,
        transcript_snapshot,
    };
    let operation_ref = operation.clone();
    let admission = match runtime
        .store_call(move |store| store.admit_blocked_generate(&resume_input, &operation_ref))
        .await
    {
        Ok(admission) => admission,
        Err(error) => {
            let _ = runtime
                .store_call({
                    let holder = routes.admission_holder.clone();
                    let operation = operation.clone();
                    move |store| store.release_owner(lease.fence, &holder, &operation)
                })
                .await;
            return Err(error);
        }
    };
    if !admission.newly_admitted {
        let holder = routes.admission_holder.clone();
        let operation = operation.clone();
        runtime
            .store_call(move |store| store.release_owner(lease.fence, &holder, &operation))
            .await?;
    }

    Ok(AdmissionState {
        admission,
        lease,
        transcript_history,
        prior_transcript_sequence,
    })
}

#[allow(clippy::too_many_arguments)]
async fn prepare_selected_first_admission_with_retry(
    runtime: &Runtime,
    input: &mut GenerateInnerInput,
    routes: &mut PreparedGenerationRoutes,
    payload_hash: GeneratePayloadHashV1,
    held_submission: Option<hull_store::HeldGenerateAdmission>,
    wake_admission: Option<hull_store::WakeGenerateAdmission>,
    route_plan: Option<&[(AttemptId, hull_providers::RouteId)]>,
    operation: &ProjectOperationRef,
    authored_effort: Option<hull_providers::ProviderEffort>,
    authored_max_output_tokens: Option<u32>,
) -> Result<FirstAdmission, RuntimeError> {
    for retry in 0..=MAX_STALE_SELECTION_RETRIES {
        let result = prepare_first_admission(
            runtime,
            input,
            routes,
            payload_hash.clone(),
            held_submission.clone(),
            wake_admission.clone(),
            operation.clone(),
        )
        .await;
        let Err(RuntimeError::Store(hull_store::StoreError::RevisionConflict)) = &result else {
            return result;
        };
        if retry == MAX_STALE_SELECTION_RETRIES
            || !seat_model_selection_revision_changed(runtime, input).await?
        {
            return result;
        }

        input.effort = authored_effort;
        input.max_output_tokens = authored_max_output_tokens;
        input.seat_model_admission = None;
        let mut registry = None;
        prepare_seat_model_selection(runtime, input, &mut registry).await?;
        apply_selected_route_request_defaults(input, registry.as_ref());
        let selected_registry = registry
            .as_ref()
            .ok_or(RuntimeError::SeatModelRouteUnavailable)?;
        *routes = runtime
            .prepare_generation_routes(RoutePreparationInput {
                run: input.run,
                attempt: input.attempt,
                scope: &input.scope,
                route_id: &input.route_id,
                route_source: &input.route_source,
                route_plan,
                wake_admission: wake_admission.as_ref(),
                tool_dispatch: input.tool_dispatch,
                route_registry: Some(selected_registry),
            })
            .await?;
        input.route_registry = registry;
    }
    Err(RuntimeError::Store(
        hull_store::StoreError::RevisionConflict,
    ))
}

async fn seat_model_selection_revision_changed(
    runtime: &Runtime,
    input: &GenerateInnerInput,
) -> Result<bool, RuntimeError> {
    let expected_revision = input
        .seat_model_admission
        .as_ref()
        .map(|admission| admission.expected_revision)
        .ok_or(RuntimeError::SeatModelRouteUnavailable)?;
    let project = input.scope.project();
    let seat = input.owner;
    let current = runtime
        .store_call(move |store| store.seat_model_selection(project, seat))
        .await?;
    Ok(current.revision != expected_revision)
}

async fn prepare_seat_model_selection(
    runtime: &Runtime,
    input: &mut GenerateInnerInput,
    route_registry: &mut Option<crate::RouteRegistry>,
) -> Result<(), RuntimeError> {
    let project = input.scope.project();
    let owner = input.owner;
    let registry = match route_registry.take() {
        Some(registry) => registry,
        None => runtime.route_registry_snapshot()?,
    };
    for retry in 0..=MAX_STALE_SELECTION_RETRIES {
        let selection = runtime
            .store_call(move |store| store.seat_model_selection(project, owner))
            .await?;
        let (target, apply_pending) = crate::seat_model::admission_target(&selection);
        let target = target.clone();
        let route = match crate::seat_model::resolve_target_route(&registry, &target) {
            Ok(route) => route,
            Err(error @ RuntimeError::SeatModelRouteUnavailable) if apply_pending => {
                let failed = runtime
                    .fail_unavailable_pending_selection(
                        project,
                        owner,
                        selection.revision,
                        &target,
                        input.operation.as_ref(),
                    )
                    .await?;
                if failed || retry == MAX_STALE_SELECTION_RETRIES {
                    return Err(error);
                }
                let latest = runtime
                    .store_call(move |store| store.seat_model_selection(project, owner))
                    .await?;
                if latest.revision == selection.revision {
                    // Store declined the transition while this seat still has active work.
                    return Err(error);
                }
                continue;
            }
            Err(error) => return Err(error),
        };
        let route_id = hull_providers::RouteId::from(route.route_id.as_str());
        input.route_id = route_id;
        input.route_source = route.source_revision.clone();
        input.seat_model_admission = Some(hull_store::SeatModelAdmission {
            expected_revision: selection.revision,
            route,
            target,
            apply_pending,
        });
        *route_registry = Some(registry);
        return Ok(());
    }
    Err(RuntimeError::SeatModelRouteUnavailable)
}

fn apply_selected_route_request_defaults(
    input: &mut GenerateInnerInput,
    route_registry: Option<&crate::RouteRegistry>,
) {
    let Some(settings) = route_registry.and_then(|registry| registry.host_settings.as_ref()) else {
        return;
    };
    if let Some((_, defaults)) = settings
        .request_defaults
        .iter()
        .find(|(configured_route, _)| configured_route.as_str() == input.route_id.as_str())
    {
        input.effort = input.effort.or(defaults.effort);
        input.max_output_tokens = input.max_output_tokens.or(defaults.max_output_tokens);
    }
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

async fn replay_blocked_existing(
    runtime: &Runtime,
    input: &GenerateInnerInput,
    payload_hash: GeneratePayloadHashV1,
) -> Result<Option<GenerateOutcome>, RuntimeError> {
    let command_id = input.command_id;
    let run = input.run;
    let attempt = input.attempt;
    let admission = runtime
        .store_call(move |store| {
            store.replay_blocked_generate(command_id, &payload_hash, run, attempt)
        })
        .await?;
    Ok(admission.map(|admission| GenerateOutcome::Submitted(admission.receipt)))
}

async fn replay_existing(
    runtime: &Runtime,
    input: &GenerateInnerInput,
    check_attempt_terminal_state: bool,
    payload_hash: GeneratePayloadHashV1,
) -> Result<Option<GenerateOutcome>, RuntimeError> {
    let command_id = input.command_id;
    let decision_retry = input.decision_retry.clone();
    let dispatch_tracking = input.retry_interrupted || decision_retry.is_some();
    let admission = runtime
        .store_call(
            move |store| match (decision_retry.as_ref(), dispatch_tracking) {
                (Some(pin), true) => store.replay_generate_for_decision_with_dispatch_tracking(
                    command_id,
                    &payload_hash,
                    pin,
                ),
                (Some(pin), false) => {
                    store.replay_generate_for_decision(command_id, &payload_hash, pin)
                }
                (None, true) => {
                    store.replay_generate_with_dispatch_tracking(command_id, &payload_hash)
                }
                (None, false) => store.replay_generate(command_id, &payload_hash),
            },
        )
        .await?;
    let Some(admission) = admission else {
        return Ok(None);
    };

    if input.decision_retry.is_some() {
        if admission.context.run != input.run
            || admission.attempt != input.attempt
            || admission.context.scope.project() != input.scope.project()
        {
            return Err(hull_store::StoreError::CommandPayloadConflict.into());
        }
        return Ok(Some(GenerateOutcome::Submitted(admission.receipt)));
    }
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
    let run_state = runtime
        .run_terminal_state(input.scope.project(), input.run, cursor)
        .await?;
    if matches!(run_state, Some(RunState::Blocked)) {
        return Err(RuntimeError::BlockedRunRequiresSafeResume);
    }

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

    match run_state {
        Some(RunState::Failed) => Err(RuntimeError::PreviousRunFailed),
        Some(RunState::Cancelled) => Err(RuntimeError::Provider(
            hull_providers::ProviderError::Cancelled,
        )),
        Some(RunState::Blocked) => Err(RuntimeError::BlockedRunRequiresSafeResume),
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
    if let Some(source) = input.portable_instruction_source.as_ref()
        && !portable_instruction_source_is_pinned(source, &run_record.context)
    {
        return Err(RuntimeError::ContextSourceUnavailable);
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
        seat_model_admission: input.seat_model_admission.clone(),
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

#[allow(clippy::too_many_lines)]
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
        seat_model_admission,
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

    if let Some(selection) = seat_model_admission {
        return store.admit_generate_with_seat_model(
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
            hull_store::GenerateSeatModelControl {
                selection: &selection,
                held: held_submission.as_ref(),
                wake: wake_admission.as_ref(),
                seat_message: None,
            },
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

#[cfg(test)]
mod portable_instruction_pin_tests {
    use super::portable_instruction_source_is_pinned;
    use hull_core::{
        ContentHash, Generation, OwnerFence, ProjectId, ProjectRelativePath, RunContext, RunId,
        Scope, SeatId, SourceRevision, TaskId,
    };

    #[test]
    fn retry_accepts_one_matching_portable_instruction_pin_only() {
        let source = SourceRevision::new(
            ProjectRelativePath::new("roles/lead.md").unwrap(),
            ContentHash::sha256(b"lead instructions"),
        );
        let context_for = |sources| {
            RunContext::new(
                RunId::new(),
                TaskId::new(),
                Scope::new(ProjectId::new(), None, None).unwrap(),
                OwnerFence::new(SeatId::new(), Generation::new(1).unwrap()),
                sources,
            )
        };

        assert!(portable_instruction_source_is_pinned(
            &source,
            &context_for(vec![source.clone()]),
        ));
        assert!(!portable_instruction_source_is_pinned(
            &source,
            &context_for(vec![source.clone(), source.clone()]),
        ));
        assert!(!portable_instruction_source_is_pinned(
            &source,
            &context_for(Vec::new())
        ));
    }
}
