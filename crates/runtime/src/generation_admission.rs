use super::{ActiveRun, DEFAULT_SEAT_SYSTEM_PROMPT, RunAdmitted, Runtime, RuntimeError};
use crate::generation_activation::GenerationActivation;
use crate::{
    generation_payload::GenerateInnerInput,
    generation_setup::{self, PreparedGenerationRoutes},
};
use hull_core::ProjectLeadState;
use hull_core::{AttemptId, ProjectId, Scope};
use hull_core::{ContentBlock, Message, MessageId, Role};

const OPERATOR_INSTRUCTIONS: &str = "You are Hull's project operator and staffing agent, represented by the project's designated Lead seat. Use project.list_seats and project.list_active_work to inspect the current roster and active work before deciding whether another seat is useful. The active-work view reports work state, not worker output or proof of completion; do not infer a result from an item disappearing. Delegate work to a seat with send_message; the seat replies with a message, and you report only what it actually reported or what you observed. Each successful send_message is a new message: do not send the same request again while waiting for a reply. When you need the user's input to proceed, use project.ask_user with at least two distinct options instead of only asking in plain text; its success ends this turn and an answer can resume the work. If Hull delegated the work, send the actual result back to hull before calling project.complete_work. If an answer was needed, continue the work first. A successful completion ends tool use, so you cannot send the result afterward. When useful, create and instruct a seat with a clear role and bounded outcome first. Repair actionable project problems with the existing tools, stay within the current project's boundaries, and report evidence honestly. Do not claim or attempt second-process Store access or app-restart support; those capabilities are not available in this single-host setup.";

fn stable_synthetic_message_id(kind: &str, identity: &str) -> MessageId {
    let name = format!("hull-runtime-system-message-v1:{kind}:{identity}");
    MessageId::from_uuid(uuid::Uuid::new_v5(
        &uuid::Uuid::NAMESPACE_URL,
        name.as_bytes(),
    ))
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

async fn add_portable_instructions(
    runtime: &Runtime,
    input: &mut GenerateInnerInput,
) -> Result<(), RuntimeError> {
    let project = input.project();
    let owner = input.owner;
    if let Some(text) = runtime
        .store_call(move |store| store.seat_role_prompt(project, owner))
        .await?
    {
        let identity = format!("{owner}:{}", input.run);
        input.messages.insert(
            0,
            Message::new(
                stable_synthetic_message_id("seat-role-prompt", &identity),
                Role::System,
                vec![ContentBlock::Text { text }],
            ),
        );
    }
    let Some(project) = project else {
        return Ok(());
    };
    if let Some((source, text)) = runtime
        .portable_seat_instructions(project, input.owner)
        .await?
    {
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
    }
    Ok(())
}

pub(super) async fn prepare(
    runtime: &Runtime,
    mut input: GenerateInnerInput,
    active_run: &ActiveRun,
) -> Result<Box<GenerationActivation>, RuntimeError> {
    add_operator_instructions(runtime, &mut input).await?;
    let wake_admission = input.wake_admission.take();
    let mut route_registry = match input.route_registry.take() {
        Some(registry) => registry,
        None => runtime.route_registry_snapshot()?,
    };
    if route_registry
        .host_settings
        .as_ref()
        .is_some_and(|settings| settings.provider_config_unavailable)
    {
        return Err(RuntimeError::ProviderConfigurationUnavailable);
    }

    add_portable_instructions(runtime, &mut input).await?;

    if input.use_seat_model_selection {
        if input.seat_model_admission.is_none() {
            prepare_seat_model_selection(runtime, &mut input, &mut route_registry).await?;
        }
        apply_selected_route_request_defaults(&mut input, &route_registry);
    }

    let routes = generation_setup::prepare_generation_routes(
        &route_registry,
        input
            .route_id
            .as_ref()
            .ok_or(RuntimeError::SeatModelRouteUnavailable)?,
    )?;

    let prior_chat_history = match input.work {
        Some((scope, _)) => {
            runtime
                .load_generation_chat_history(scope.project(), input.owner)
                .await?
        }
        None => runtime.load_host_chat_history().await?,
    };

    let (admission, host_mcp_project, transcript_history, prior_transcript_sequence) =
        prepare_first_admission(runtime, &input, &routes, wake_admission).await?;

    let GenerateInnerInput {
        work,
        messages,
        max_output_tokens,
        effort,
        admission_receipt,
        ..
    } = input;
    let scope = work.map(|(scope, _)| scope);
    let task = work.map(|(_, task)| task);
    let PreparedGenerationRoutes {
        route,
        provider,
        fallbacks,
        ..
    } = routes;
    let context = admission;
    let run = context.run;
    let owner = context.owner;
    let default_system_message =
        crate::generation_activation::default_system_message(if scope.is_some() {
            DEFAULT_SEAT_SYSTEM_PROMPT
        } else {
            crate::tools::host::HULL_LEAD_PROMPT
        });
    let attempt = AttemptId::FIRST;
    runtime.inner.tool_activity.set_attempt(run, attempt);
    // A recipient can cancel immediately after this notification.
    let admitted = RunAdmitted {
        project: scope.as_ref().map(Scope::project),
        task,
        run,
        attempt,
        owner,
    };
    if let Some(receipt) = admission_receipt {
        // A dropped observer must not affect the admitted run.
        let _send_result = receipt.send(admitted);
    }

    Ok(Box::new(GenerationActivation {
        attempt,
        scope,
        messages,
        max_output_tokens,
        effort,
        route,
        provider,
        fallbacks,
        context,
        host_mcp_project,
        transcript_history,
        prior_chat_history,
        prior_transcript_sequence,
        default_system_message,
        cancellation: active_run.cancellation.clone(),
    }))
}

async fn prepare_seat_model_selection(
    runtime: &Runtime,
    input: &mut GenerateInnerInput,
    registry: &mut crate::RouteRegistry,
) -> Result<(), RuntimeError> {
    let project = input.project();
    let owner = input.owner;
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
    let selection = runtime.load_seat_model(project, owner).await?;
    let (target, apply_pending) = crate::seat_model::admission_target(&selection);
    let target = target.cloned();
    let route = match crate::seat_model::resolve_target_route(registry, target.as_ref()) {
        Ok(route) => route,
        Err(error @ RuntimeError::SeatModelRouteUnavailable) if apply_pending => {
            if target.is_some() {
                runtime
                    .fail_unavailable_pending_selection(project, owner, selection.revision)
                    .await?;
            }
            return Err(error);
        }
        Err(error) => return Err(error),
    };
    input.route_id = Some(hull_providers::RouteId::from(route.route_id.as_str()));
    input.seat_model_admission = Some(hull_store::SeatModelAdmission {
        expected_revision: selection.revision,
        route,
        apply_pending,
    });
    Ok(())
}

fn apply_selected_route_request_defaults(
    input: &mut GenerateInnerInput,
    route_registry: &crate::RouteRegistry,
) {
    let Some(settings) = route_registry.host_settings.as_ref() else {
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
) -> Result<(hull_core::RunContext, Option<ProjectId>, Vec<Message>, u64), RuntimeError> {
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
    let run = hull_core::NewRun {
        id: input.run,
        route_id: routes.route.id.as_str().to_owned(),
        model: routes.route.model.clone(),
        target: input.target(),
        seat: input.owner,
    };
    let selection = input.seat_model_admission.clone();
    let pending_message = input.pending_message.clone();
    let changes = runtime.inner.changes.clone();
    let host_mcp_project = input.host_mcp_project;
    if let Some(project) = host_mcp_project {
        runtime.bound_project_root(project).await?;
    }
    let (decision, host_mcp_project) = runtime
        .store_call(move |store| {
            let (admitted, host_mcp_project) = store.admit_generate_with_host_mcp_scope(
                &run,
                hull_store::GenerateAdmissionOptions {
                    selection: selection.as_ref(),
                    wake: wake_admission.as_ref(),
                    initial_user_turn: initial_user_turn.as_ref(),
                    pending_message: pending_message.as_ref(),
                },
                host_mcp_project,
            )?;
            // Admission is durable even if its asynchronous waiter is dropped.
            drop(changes.send(crate::RuntimeChange::Run(crate::RunChange {
                project: admitted.project(),
                owner: admitted.owner,
                run: admitted.run,
                state: Some(hull_core::RunState::Running),
            })));
            Ok((admitted, host_mcp_project))
        })
        .await?;

    Ok((
        decision,
        host_mcp_project,
        initial_user_turn_message.into_iter().collect(),
        prior_transcript_sequence,
    ))
}
