use crate::{
    ContentBlock, Message, MessageId, Role, Runtime, RuntimeError, generation_activation,
    has_hook_completion, hook_runtime, hooks, latest_user_prompt,
};
use hull_core::{OwnerFence, ProjectId, ToolSchema};

async fn prepare_session_start(
    runtime: &Runtime,
    activation: &mut generation_activation::GenerationActivation,
) -> Result<(), RuntimeError> {
    let operation_ref = activation.scope.project();
    let prior_hook_calls = hook_runtime::hook_audit_call_ids(&activation.transcript_history);
    let hooks_already_ran = !prior_hook_calls.is_empty();
    if let Some(paths) = runtime.hook_paths_for_project(activation.scope.project())
        && !hooks_already_ran
    {
        let event_matcher = if activation.retry_interrupted {
            "resume"
        } else {
            "startup"
        };
        let (hook_messages, next_sequence) = runtime
            .run_session_start_hooks(
                paths,
                &activation.context,
                activation.attempt,
                event_matcher,
                activation.prior_transcript_sequence,
                activation.cancellation.clone(),
                operation_ref,
            )
            .await?;
        activation.prior_transcript_sequence = next_sequence;
        activation.transcript_history.extend(hook_messages);
    } else if hooks_already_ran && !has_hook_completion(&activation.transcript_history) {
        let notice = Message::new(
            MessageId::new(),
            Role::System,
            vec![ContentBlock::Text {
                text: "The SessionStart hook event was interrupted. Hull did not replay completed or remaining handlers because external outcomes may be uncertain.".to_owned(),
            }],
        );
        activation.prior_transcript_sequence =
            activation.prior_transcript_sequence.saturating_add(1);
        runtime
            .persist_transcript(
                activation.scope.project(),
                activation.run,
                activation.attempt,
                activation.prior_transcript_sequence,
                notice.clone(),
                activation.lease.fence,
                operation_ref,
            )
            .await?;
        activation.transcript_history.push(notice);
    }

    Ok(())
}

pub(super) async fn prepare(
    runtime: &Runtime,
    activation: &mut generation_activation::GenerationActivation,
    persist_user_turn: bool,
) -> Result<(Option<String>, Option<RuntimeError>), RuntimeError> {
    let operation_ref = activation.scope.project();
    prepare_session_start(runtime, activation).await?;

    if persist_user_turn {
        for message in activation
            .messages
            .iter()
            .filter(|message| message.role() == Role::User)
        {
            activation.prior_transcript_sequence =
                activation.prior_transcript_sequence.saturating_add(1);
            runtime
                .persist_transcript(
                    activation.scope.project(),
                    activation.run,
                    activation.attempt,
                    activation.prior_transcript_sequence,
                    message.clone(),
                    activation.lease.fence,
                    operation_ref,
                )
                .await?;
            activation.transcript_history.push(message.clone());
        }
    }

    let mut prompt_veto = None;
    let mut pre_dispatch_error = None;
    if let Some(paths) = runtime.hook_paths_for_project(activation.scope.project()) {
        let prompt = latest_user_prompt(&activation.messages);
        if let Some(prompt) = prompt {
            match runtime
                .run_user_prompt_submit_hooks(
                    paths,
                    &activation.context,
                    activation.attempt,
                    activation.prior_transcript_sequence,
                    prompt,
                    activation.cancellation.clone(),
                    operation_ref,
                )
                .await
            {
                Ok((hook_messages, decision, next_sequence)) => {
                    activation.prior_transcript_sequence = next_sequence;
                    activation.transcript_history.extend(hook_messages);
                    if let Some(context_text) = decision.additional_context() {
                        let message = Message::new(
                            MessageId::new(),
                            Role::System,
                            vec![ContentBlock::Text {
                                text: format!(
                                    "Context from UserPromptSubmit hooks:\n{context_text}"
                                ),
                            }],
                        );
                        activation.prior_transcript_sequence =
                            activation.prior_transcript_sequence.saturating_add(1);
                        runtime
                            .persist_transcript(
                                activation.scope.project(),
                                activation.run,
                                activation.attempt,
                                activation.prior_transcript_sequence,
                                message.clone(),
                                activation.lease.fence,
                                operation_ref,
                            )
                            .await?;
                        activation.transcript_history.push(message);
                    }
                    if let hooks::BeforeDispatchDecision::Veto { reason } = decision {
                        prompt_veto = Some(reason);
                    }
                }
                Err(error) => pre_dispatch_error = Some(error),
            }
        }
    }

    Ok((prompt_veto, pre_dispatch_error))
}

pub(super) async fn prepare_tool_schemas(
    runtime: &Runtime,
    project: ProjectId,
    has_tools: bool,
    dispatch_ready: bool,
    fence: OwnerFence,
) -> Result<Vec<ToolSchema>, RuntimeError> {
    let has_project_team_tools = has_tools
        && (runtime
            .inner
            .tools
            .iter()
            .any(|((tool_project, _), registration)| {
                (tool_project.is_none() || *tool_project == Some(project))
                    && registration.backend.requires_project_lead().is_some()
            })
            || runtime
                .inner
                .project_host_contexts
                .read()
                .is_ok_and(|contexts| {
                    contexts.get(&project).is_some_and(|context| {
                        context.tools.values().any(|registration| {
                            registration.backend.requires_project_lead().is_some()
                        })
                    })
                }));
    let project_lead_matches = if has_project_team_tools && dispatch_ready {
        runtime.active_project_lead_matches(project, fence).await?
    } else {
        false
    };
    let mut tool_schemas = runtime
        .inner
        .tools
        .iter()
        .filter(|_| has_tools)
        .filter(|((tool_project, _), _)| tool_project.is_none() || *tool_project == Some(project))
        .filter(|(_, registration)| {
            registration.backend.requires_project_lead().is_none() || project_lead_matches
        })
        .map(|(_, registration)| registration)
        .map(|registration| registration.schema().clone())
        .collect::<Vec<_>>();
    if has_tools
        && let Ok(contexts) = runtime.inner.project_host_contexts.read()
        && let Some(context) = contexts.get(&project)
    {
        tool_schemas.extend(
            context
                .tools
                .values()
                .filter(|registration| {
                    registration.backend.requires_project_lead().is_none() || project_lead_matches
                })
                .map(|registration| registration.schema().clone()),
        );
    }
    if dispatch_ready
        && has_tools
        && !tool_schemas.iter().any(|schema| schema.name == "skill")
        && let Some(registration) = runtime.project_skill_registration(project).await
    {
        tool_schemas.push(registration.schema().clone());
    }
    tool_schemas.sort_by(|left, right| left.name.cmp(&right.name));
    Ok(tool_schemas)
}
