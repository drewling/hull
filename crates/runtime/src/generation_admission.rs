use super::{ActiveRun, PromptId, RunAdmitted, Runtime, RuntimeError};
use crate::generation_activation::GenerationActivation;
use crate::prompt_context::PromptLayerKind;
use crate::{
    generation_payload::GenerateInnerInput,
    generation_setup::{self, PreparedGenerationRoutes},
};
use hull_core::ProjectLeadState;
use hull_core::{AttemptId, Scope};
use hull_core::{ContentBlock, Message, MessageId, Role};

fn stable_synthetic_message_id(kind: &str, identity: &str) -> MessageId {
    let name = format!("hull-runtime-system-message-v1:{kind}:{identity}");
    MessageId::from_uuid(uuid::Uuid::new_v5(
        &uuid::Uuid::NAMESPACE_URL,
        name.as_bytes(),
    ))
}

/// The seat's saved role and, for a project lead, the lead's instructions, in the order the
/// model reads them after its other system instructions.
pub(crate) async fn standing_instructions(
    runtime: &Runtime,
    project: Option<hull_core::ProjectId>,
    seat: hull_core::SeatId,
) -> Result<Vec<(PromptLayerKind, String)>, RuntimeError> {
    let mut instructions = Vec::new();
    if let Some(role) = runtime
        .store_call(move |store| store.seat_role_prompt(project, seat))
        .await?
    {
        instructions.push((PromptLayerKind::SeatRole, role));
    }
    if let Some(project) = project {
        let designation = runtime.project_lead_designation(project).await?;
        if designation.state == ProjectLeadState::Designated && designation.seat == Some(seat) {
            instructions.push((
                PromptLayerKind::ProjectLead,
                runtime.prompt_text(PromptId::ProjectLead).await?,
            ));
        }
    }
    Ok(instructions)
}

async fn add_standing_instructions(
    runtime: &Runtime,
    input: &mut GenerateInnerInput,
) -> Result<(), RuntimeError> {
    let instructions = standing_instructions(runtime, input.project(), input.owner).await?;
    for (position, (kind, text)) in instructions.into_iter().enumerate() {
        let identity = format!("{}:{}", input.owner, input.run);
        let kind = if kind == PromptLayerKind::SeatRole {
            "seat-role-prompt"
        } else {
            "operator-instructions"
        };
        input.messages.insert(
            position,
            Message::new(
                stable_synthetic_message_id(kind, &identity),
                Role::System,
                vec![ContentBlock::Text { text }],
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
    let wake_admission = input.wake_admission.take();
    let route_registry = match input.route_registry.take() {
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

    add_standing_instructions(runtime, &mut input).await?;

    // Senders name no route: the seat's model, effort and speed are decided here, once.
    let chosen = match &input.route_id {
        Some(_) => None,
        None => Some(
            runtime
                .resolve_seat_route(&route_registry, input.project(), input.owner)
                .await?,
        ),
    };
    let route_id = input.route_id.take().unwrap_or_else(|| {
        hull_providers::RouteId::from(
            chosen
                .as_ref()
                .map_or_default(|chosen| chosen.account.as_str()),
        )
    });
    let requested = input.effort.take();
    let mut routes = generation_setup::prepare_generation_routes(
        route_registry,
        &route_id,
        chosen.as_ref().map(|chosen| chosen.model.as_str()),
        &crate::ProviderRequestDefaults {
            effort: requested
                .clone()
                .or_else(|| chosen.as_ref().and_then(|chosen| chosen.effort.clone())),
            max_output_tokens: input.max_output_tokens,
        },
    )?;
    if let Some(chosen) = chosen {
        // The seat's "model default" is not the route's configured level.
        if requested.is_none() && chosen.effort.is_none() {
            routes.defaults.effort = None;
        }
        routes.route.service_tier = chosen.speed;
    }
    // A quick reply runs as this turn does.
    drop(
        active_run
            .request
            .set((routes.route.clone(), routes.defaults.effort.clone())),
    );

    let ((admission, fresh), transcript_history) =
        prepare_first_admission(runtime, &input, &routes, wake_admission).await?;
    for message in &transcript_history {
        if !input
            .messages
            .iter()
            .any(|existing| existing.id() == message.id())
        {
            input.messages.push(message.clone());
        }
    }
    if fresh {
        runtime.end_hook_session(input.owner);
        let text = "This chat starts fresh with this task. Use search_chat_history if the task refers to earlier messages.".to_owned();
        input.messages.insert(
            0,
            Message::new(
                stable_synthetic_message_id(
                    "fresh-start",
                    &format!("{}:{}", input.owner, input.run),
                ),
                Role::System,
                vec![ContentBlock::Text { text }],
            ),
        );
    }

    let GenerateInnerInput {
        work,
        messages,
        admission_receipt,
        ..
    } = input;
    let scope = work.map(|(scope, _)| scope);
    let task = work.map(|(_, task)| task);
    let PreparedGenerationRoutes {
        route,
        provider,
        defaults,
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
    let base = if scope.is_some() {
        PromptId::Seat
    } else {
        PromptId::HullChat
    };
    let default_system_message =
        crate::generation_activation::default_system_message(&runtime.prompt_text(base).await?);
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
        max_output_tokens: defaults.max_output_tokens,
        effort: defaults.effort,
        route,
        provider,
        context,
        transcript_history,
        prior_chat_history: Vec::new(),
        default_system_message,
        cancellation: active_run.cancellation.clone(),
    }))
}

async fn prepare_first_admission(
    runtime: &Runtime,
    input: &GenerateInnerInput,
    routes: &PreparedGenerationRoutes,
    wake_admission: Option<(hull_core::WakeId, Option<String>)>,
) -> Result<((hull_core::RunContext, bool), Vec<Message>), RuntimeError> {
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
            let transcript = store
                .transcripts_for_run(admitted.run)?
                .into_iter()
                .map(|entry| entry.message)
                .collect();
            Ok(((admitted, fresh), transcript))
        })
        .await?;

    Ok((decision, initial_user_turn))
}
