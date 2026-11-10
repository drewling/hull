use super::{Runtime, RuntimeError};
use crate::{
    generation_payload::{self, GenerateInnerInput},
    generation_setup::{PreparedGenerationRoutes, RoutePreparationInput},
};
use hull_core::{ContentBlock, Message, MessageId, Role, RunState, RunTarget, SourceRevision};
use hull_store::{CommitReceipt, ProjectLeadState};

const OPERATOR_INSTRUCTIONS: &str = "You are Hull's project operator and staffing agent, represented by the project's designated Lead seat. Use project.list_seats and project.list_active_work to inspect the current roster and active work before deciding whether another seat is useful. The active-work view reports work state, not worker output or proof of completion; do not infer a result from an item disappearing. Delegate work to a seat with send_message; the seat replies with a message, and you report only what it actually reported or what you observed. When useful, create and instruct a seat with a clear role and bounded outcome first. Repair actionable project problems with the existing tools, stay within the current project's boundaries, and report evidence honestly. Do not claim or attempt second-process Store access or app-restart support; those capabilities are not available in this single-host setup.";

fn stable_synthetic_message_id(kind: &str, identity: &str) -> MessageId {
    let name = format!("hull-runtime-system-message-v1:{kind}:{identity}");
    MessageId::from_uuid(uuid::Uuid::new_v5(
        &uuid::Uuid::NAMESPACE_URL,
        name.as_bytes(),
    ))
}

pub(super) struct PreparedGenerationAdmission {
    pub(super) input: GenerateInnerInput,
    pub(super) routes: PreparedGenerationRoutes,
    pub(super) admission: hull_store::GenerateAdmission,
    pub(super) transcript_history: Vec<hull_core::Message>,
    pub(super) prior_chat_history: Vec<hull_core::Message>,
    pub(super) prior_transcript_sequence: u64,
}

async fn add_operator_instructions(
    runtime: &Runtime,
    input: &mut GenerateInnerInput,
) -> Result<(), RuntimeError> {
    let Some(project) = input.project() else {
        return Ok(());
    };
    let designation = runtime.project_lead_designation(project).await?;
    if designation.state != ProjectLeadState::Designated || designation.seat != Some(input.owner) {
        return Ok(());
    }

    let identity = format!("{project}:{}:{}", input.owner, input.run);
    input.messages.insert(
        0,
        Message::new(
            stable_synthetic_message_id("operator-instructions", &identity),
            Role::System,
            vec![ContentBlock::Text {
                text: OPERATOR_INSTRUCTIONS.to_owned(),
            }],
        ),
    );
    Ok(())
}

struct AdmissionState {
    admission: hull_store::GenerateAdmission,
    transcript_history: Vec<hull_core::Message>,
    prior_transcript_sequence: u64,
}

struct FirstAdmissionInput {
    command_id: hull_core::CommandId,
    run: hull_core::RunId,
    route_id: String,
    model: String,
    target: RunTarget,
    route_source: crate::SourceRevision,
    portable_instruction_source: Option<SourceRevision>,
    owner: hull_core::SeatId,
    wake_admission: Option<hull_store::WakeGenerateAdmission>,
    seat_model_admission: Option<hull_store::SeatModelAdmission>,
    initial_user_turn: Option<Message>,
}

async fn add_portable_instructions(
    runtime: &Runtime,
    input: &mut GenerateInnerInput,
) -> Result<(), RuntimeError> {
    let Some(project) = input.project() else {
        return Ok(());
    };
    match runtime
        .portable_seat_instructions(project, input.owner)
        .await
    {
        Ok(Some((source, text))) => {
            let identity = format!(
                "{}:{}:{}:{}:{}",
                project, input.owner, input.run, source.path, source.content_hash,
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
        Err(error) => Err(error),
    }
}

#[allow(clippy::too_many_lines)]
pub(super) async fn prepare(
    runtime: &Runtime,
    mut input: GenerateInnerInput,
) -> Result<Box<PreparedGenerationAdmission>, RuntimeError> {
    generation_payload::validate(&input)?;
    add_operator_instructions(runtime, &mut input).await?;
    let route_plan = input.route_plan.take();
    let wake_admission = input.wake_admission.take();
    let mut route_registry = input.route_registry.take();

    add_portable_instructions(runtime, &mut input).await?;

    if input.use_seat_model_selection && input.seat_model_admission.is_none() {
        prepare_seat_model_selection(runtime, &mut input, &mut route_registry).await?;
    }
    if input.use_seat_model_selection && input.seat_model_admission.is_some() {
        apply_selected_route_request_defaults(&mut input, route_registry.as_ref());
    }

    let routes = runtime
        .prepare_generation_routes(RoutePreparationInput {
            project: input.project(),
            route_id: &input.route_id,
            route_source: &input.route_source,
            route_plan: route_plan.as_deref(),
            tool_dispatch: input.tool_dispatch,
            route_registry: route_registry.as_ref(),
        })
        .await?;

    let prior_chat_history = if input.retry_interrupted || input.decision_retry.is_some() {
        Vec::new()
    } else {
        match (input.project(), input.task) {
            (Some(project), task) => {
                runtime
                    .load_completed_chat_history(project, input.owner, task)
                    .await?
            }
            (None, _) => runtime.load_host_chat_history().await?,
        }
    };

    let state = if input.retry_interrupted {
        prepare_retry_admission(runtime, &input, &routes).await?
    } else {
        prepare_first_admission(runtime, &input, &routes, wake_admission).await?
    };

    Ok(Box::new(PreparedGenerationAdmission {
        input,
        routes,
        admission: state.admission,
        transcript_history: state.transcript_history,
        prior_chat_history,
        prior_transcript_sequence: state.prior_transcript_sequence,
    }))
}

async fn prepare_seat_model_selection(
    runtime: &Runtime,
    input: &mut GenerateInnerInput,
    route_registry: &mut Option<crate::RouteRegistry>,
) -> Result<(), RuntimeError> {
    let project = input.project().ok_or(RuntimeError::InvalidRouteSet)?;
    let owner = input.owner;
    let registry = match route_registry.take() {
        Some(registry) => registry,
        None => runtime.route_registry_snapshot()?,
    };
    let selection = runtime
        .store_call(move |store| store.seat_model_selection(project, owner))
        .await?;
    let (target, apply_pending) = crate::seat_model::admission_target(&selection);
    let target = target.clone();
    let route = match crate::seat_model::resolve_target_route(&registry, &target) {
        Ok(route) => route,
        Err(error @ RuntimeError::SeatModelRouteUnavailable) if apply_pending => {
            runtime
                .fail_unavailable_pending_selection(project, owner, selection.revision, &target)
                .await?;
            return Err(error);
        }
        Err(error) => return Err(error),
    };
    input.route_id = hull_providers::RouteId::from(route.route_id.as_str());
    input.route_source = route.source_revision.clone();
    input.seat_model_admission = Some(hull_store::SeatModelAdmission {
        expected_revision: selection.revision,
        route,
        target,
        apply_pending,
    });
    *route_registry = Some(registry);
    Ok(())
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

async fn prepare_retry_admission(
    runtime: &Runtime,
    input: &GenerateInnerInput,
    routes: &PreparedGenerationRoutes,
) -> Result<AdmissionState, RuntimeError> {
    let project = input.project().ok_or(RuntimeError::InvalidRouteSet)?;
    let run = input.run;
    let record = runtime
        .store_call(move |store| store.run_record(project, run))
        .await?
        .ok_or(RuntimeError::StartupReconciliationRequired)?;
    if record.state != RunState::Interrupted
        || record.context.target != input.target()
        || record.context.owner != input.owner
        || record.route_id != routes.route.id.as_str()
        || record.model != routes.route.model
    {
        return Err(RuntimeError::StartupReconciliationRequired);
    }

    let (transcript_history, prior_transcript_sequence) = runtime
        .load_transcript_history_with_snapshot(input.run)
        .await?;
    let admission = hull_store::GenerateAdmission {
        receipt: CommitReceipt { last_cursor: None },
        context: record.context,
    };

    Ok(AdmissionState {
        admission,
        transcript_history,
        prior_transcript_sequence,
    })
}

async fn prepare_first_admission(
    runtime: &Runtime,
    input: &GenerateInnerInput,
    routes: &PreparedGenerationRoutes,
    wake_admission: Option<hull_store::WakeGenerateAdmission>,
) -> Result<AdmissionState, RuntimeError> {
    let initial_user_turn_message = if input.persist_user_turn {
        input
            .messages
            .iter()
            .find(|message| message.role() == Role::User)
            .cloned()
    } else {
        None
    };
    let initial_user_turn = initial_user_turn_message.clone();
    let prior_transcript_sequence = u64::from(initial_user_turn.is_some());
    let admission_input = FirstAdmissionInput {
        command_id: input.command_id,
        run: input.run,
        route_id: routes.route.id.as_str().to_owned(),
        model: routes.route.model.clone(),
        target: input.target(),
        route_source: input.route_source.clone(),
        portable_instruction_source: input.portable_instruction_source.clone(),
        owner: input.owner,
        wake_admission,
        seat_model_admission: input.seat_model_admission.clone(),
        initial_user_turn,
    };
    let decision = runtime
        .store_call(move |store| admit_first_generate(&store, admission_input))
        .await?;

    Ok(AdmissionState {
        admission: decision,
        transcript_history: initial_user_turn_message.into_iter().collect(),
        prior_transcript_sequence,
    })
}

#[allow(clippy::too_many_lines)]
fn admit_first_generate(
    store: &hull_store::Store,
    input: FirstAdmissionInput,
) -> Result<hull_store::GenerateAdmission, hull_store::StoreError> {
    let FirstAdmissionInput {
        command_id,
        run,
        route_id,
        model,
        target,
        route_source,
        portable_instruction_source,
        owner,
        wake_admission,
        seat_model_admission,
        initial_user_turn,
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
    store.admit_generate(
        command_id,
        &hull_store::NewRun {
            id: run,
            target,
            seat: owner,
            route_id,
            model,
        },
        &sources,
        hull_store::GenerateAdmissionOptions {
            selection: seat_model_admission.as_ref(),
            wake: wake_admission.as_ref(),
            initial_user_turn: initial_user_turn.as_ref(),
        },
    )
}
