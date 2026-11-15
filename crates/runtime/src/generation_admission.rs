use super::{Runtime, RuntimeError};
use crate::{
    generation_payload::{self, GenerateInnerInput},
    generation_setup::{PreparedGenerationRoutes, RoutePreparationInput},
};
use hull_core::ProjectLeadState;
use hull_core::{ContentBlock, Message, MessageId, Role, RunTarget};

const OPERATOR_INSTRUCTIONS: &str = "You are Hull's project operator and staffing agent, represented by the project's designated Lead seat. Use project.list_seats and project.list_active_work to inspect the current roster and active work before deciding whether another seat is useful. The active-work view reports work state, not worker output or proof of completion; do not infer a result from an item disappearing. Delegate work to a seat with send_message; the seat replies with a message, and you report only what it actually reported or what you observed. Each successful send_message is a new message: do not send the same request again while waiting for a reply. When you need the user's input to proceed, use project.ask_user with at least two distinct options instead of only asking in plain text; its success ends this turn and an answer can resume the work. If Hull delegated the work, send the actual result back to hull before calling project.complete_work. If an answer was needed, continue the work first. A successful completion ends tool use, so you cannot send the result afterward. Never resend if the send outcome is unknown. When useful, create and instruct a seat with a clear role and bounded outcome first. Repair actionable project problems with the existing tools, stay within the current project's boundaries, and report evidence honestly. Do not claim or attempt second-process Store access or app-restart support; those capabilities are not available in this single-host setup.";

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
    owner: hull_core::SeatId,
    wake_admission: Option<hull_store::WakeGenerateAdmission>,
    seat_model_admission: Option<hull_store::SeatModelAdmission>,
    initial_user_turn: Option<Message>,
    pending_message: Option<hull_store::PendingMessage>,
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
            Ok(())
        }
        Ok(None) => Ok(()),
        Err(error) => Err(error),
    }
}

pub(super) async fn prepare(
    runtime: &Runtime,
    mut input: GenerateInnerInput,
) -> Result<Box<PreparedGenerationAdmission>, RuntimeError> {
    generation_payload::validate(&input)?;
    add_operator_instructions(runtime, &mut input).await?;
    let wake_admission = input.wake_admission.take();
    let mut route_registry = input.route_registry.take();
    if route_registry.is_none() {
        route_registry = Some(runtime.route_registry_snapshot()?);
    }
    if route_registry
        .as_ref()
        .and_then(|registry| registry.host_settings.as_ref())
        .is_some_and(|settings| settings.provider_config_unavailable)
    {
        return Err(RuntimeError::ProviderConfigurationUnavailable);
    }

    add_portable_instructions(runtime, &mut input).await?;

    if input.use_seat_model_selection && input.seat_model_admission.is_none() {
        prepare_seat_model_selection(runtime, &mut input, &mut route_registry).await?;
    }
    if input.use_seat_model_selection && input.seat_model_admission.is_some() {
        apply_selected_route_request_defaults(&mut input, route_registry.as_ref());
    }

    let routes = runtime
        .prepare_generation_routes(RoutePreparationInput {
            route_id: input
                .route_id
                .as_ref()
                .ok_or(RuntimeError::SeatModelRouteUnavailable)?,
            tool_dispatch: input.tool_dispatch,
            route_registry: route_registry.as_ref(),
        })
        .await?;

    let prior_chat_history = match input.work {
        Some((scope, _)) => {
            runtime
                .load_completed_chat_history(scope.project(), input.owner)
                .await?
        }
        None => runtime.load_host_chat_history().await?,
    };

    let state = prepare_first_admission(runtime, &input, &routes, wake_admission).await?;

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
    let project = input.project();
    let owner = input.owner;
    let mut registry = match route_registry.take() {
        Some(registry) => registry,
        None => runtime.route_registry_snapshot()?,
    };
    if registry.host_settings.is_none()
        && let Some(route) = input
            .route_id
            .as_ref()
            .filter(|route| registry.routes.contains_key(*route))
    {
        registry.host_settings = Some(crate::HostProviderRouteSettings {
            default_route: Some(route.clone()),
            configured_routes: registry.routes.keys().cloned().collect(),
            ..crate::HostProviderRouteSettings::default()
        });
    }
    let selection = runtime
        .load_pinned_seat_model(project, owner, &registry)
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
    input.route_id = Some(hull_providers::RouteId::from(route.route_id.as_str()));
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
        .find(|(configured_route, _)| {
            input
                .route_id
                .as_ref()
                .is_some_and(|route| configured_route == route)
        })
    {
        input.effort = input.effort.or(defaults.effort);
        input.max_output_tokens = input.max_output_tokens.or(defaults.max_output_tokens);
    }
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
        owner: input.owner,
        wake_admission,
        seat_model_admission: input.seat_model_admission.clone(),
        initial_user_turn,
        pending_message: input.pending_message.clone(),
    };
    let changes = runtime.inner.changes.clone();
    let decision = runtime
        .store_call(move |store| {
            let admitted = admit_first_generate(&store, admission_input)?;
            // Admission is durable even if its asynchronous waiter is dropped.
            drop(changes.send(crate::RuntimeChange::Run(crate::RunChange {
                project: admitted.context.project(),
                owner: admitted.context.owner,
                run: admitted.context.run,
                state: Some(hull_core::RunState::Running),
            })));
            Ok(admitted)
        })
        .await?;

    Ok(AdmissionState {
        admission: decision,
        transcript_history: initial_user_turn_message.into_iter().collect(),
        prior_transcript_sequence,
    })
}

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
        owner,
        wake_admission,
        seat_model_admission,
        initial_user_turn,
        pending_message,
    } = input;
    store.admit_generate(
        command_id,
        &hull_store::NewRun {
            id: run,
            target,
            seat: owner,
            route_id,
            model,
        },
        hull_store::GenerateAdmissionOptions {
            selection: seat_model_admission.as_ref(),
            wake: wake_admission.as_ref(),
            initial_user_turn: initial_user_turn.as_ref(),
            pending_message: pending_message.as_ref(),
        },
    )
}
