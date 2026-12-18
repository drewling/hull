use super::{ActiveRun, DEFAULT_SEAT_SYSTEM_PROMPT, RunAdmitted, Runtime, RuntimeError};
use crate::generation_activation::GenerationActivation;
use crate::{
    generation_payload::GenerateInnerInput,
    generation_setup::{self, PreparedGenerationRoutes},
};
use hull_core::ProjectLeadState;
use hull_core::{AttemptId, Scope};
use hull_core::{ContentBlock, Message, MessageId, Role};

const OPERATOR_INSTRUCTIONS: &str = "You lead this project's team of AI agents. Do the request yourself with your tools when one agent can do it; add or message seats when the work needs separate roles, parallel work or an independent check. Assign concrete work directly to its owner. Do not create seats just to relay messages, stand by, check readiness or repeat a plan. Start independent work now and request review when there is a change to review. Before delegating, check the roster and its work with project.list_seats and project.list_active_work; active work shows state, not output or proof of completion. Delegate with send_message, passing the user's full request including links and named skills, and send it once: the seat's reply arrives as your next message. Report only what a seat reported or what you observed. An answer to project.ask_user resumes this work. Your final answer, or your project.complete_work result, goes back to whoever sent you the message automatically, unless you already sent it with send_message final true; updates to Hull arrive with that answer. For a question that needs Hull now, use wait_for_reply true. Group seats into pods by function: create the pod with project.create_pod, then pass its ID as pod to project.create_seat. Give every seat a unique name, a clear role and a bounded outcome, put how it should always work in role_prompt (instructions reach only its first task), pick its model and effort from seat_models in project.list_seats (pass include_models: true), and remove seats you no longer need with project.remove_seat. Stay within this project.";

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
    let route_resolved = input.route_registry.is_some();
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
        if !route_resolved {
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

    let (history_project, history_seat) = match input.work {
        Some((scope, _)) => (Some(scope.project()), input.owner),
        None => (None, hull_core::SeatId::HULL_LEAD),
    };
    let mut prior_chat_history = runtime
        .load_generation_chat_history(history_project, history_seat)
        .await?;

    let ((admission, fresh), transcript_history, prior_transcript_sequence) =
        prepare_first_admission(runtime, &input, &routes, wake_admission).await?;
    if fresh {
        prior_chat_history.clear();
        input.messages.insert(
            0,
            Message::new(
                stable_synthetic_message_id("fresh-start", &format!("{}:{}", input.owner, input.run)),
                Role::System,
                vec![ContentBlock::Text {
                    text: "This chat starts fresh with this task. Use search_chat_history if the task refers to earlier messages.".into(),
                }],
            ),
        );
    }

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
    if crate::request_images::image_count(&messages) > 0
        && !runtime.accepts_images(&route.id, &route.model).await
    {
        return Err(RuntimeError::ImagesUnsupported {
            model: route.model.clone(),
        });
    }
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
    let route = runtime.resolve_seat_route(registry, project, owner).await?;
    input.route_id = Some(hull_providers::RouteId::from(route.route_id.as_str()));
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
        if input.effort.is_none() {
            input.effort.clone_from(&defaults.effort);
        }
        input.max_output_tokens = input.max_output_tokens.or(defaults.max_output_tokens);
    }
}

async fn prepare_first_admission(
    runtime: &Runtime,
    input: &GenerateInnerInput,
    routes: &PreparedGenerationRoutes,
    wake_admission: Option<(hull_core::WakeId, Option<String>)>,
) -> Result<((hull_core::RunContext, bool), Vec<Message>, u64), RuntimeError> {
    let initial_user_turn = if input.persist_user_turn {
        input
            .messages
            .iter()
            .rev()
            .find(|message| message.role() == Role::User)
            .cloned()
    } else {
        None
    };
    let run = hull_core::NewRun {
        id: input.run,
        route_id: routes.route.id.as_str().to_owned(),
        model: routes.route.model.clone(),
        target: input.target(),
        seat: input.owner,
    };
    let pending_message = input.pending_message.clone();
    let changes = runtime.inner.changes.clone();
    let (decision, initial_user_turn) = runtime
        .store_call(move |store| {
            let admitted = store.admit_generate(
                &run,
                hull_store::GenerateAdmissionOptions {
                    wake: wake_admission
                        .as_ref()
                        .map(|(wake, context)| (*wake, context.as_deref())),
                    initial_user_turn: initial_user_turn.as_ref(),
                    pending_message: pending_message.as_ref(),
                },
            )?;
            let fresh = store.starts_fresh(admitted.run)?;
            // Admission is durable even if its asynchronous waiter is dropped.
            drop(changes.send(crate::RuntimeChange::Run(crate::RunChange {
                project: admitted.project(),
                owner: admitted.owner,
                run: admitted.run,
                state: Some(hull_core::RunState::Running),
            })));
            Ok(((admitted, fresh), initial_user_turn))
        })
        .await?;

    let prior_transcript_sequence = u64::from(initial_user_turn.is_some());
    Ok((
        decision,
        initial_user_turn.into_iter().collect(),
        prior_transcript_sequence,
    ))
}
