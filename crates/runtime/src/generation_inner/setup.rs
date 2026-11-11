use crate::{
    ContentBlock, Message, MessageId, Role, Runtime, RuntimeError, generation_activation,
    has_hook_completion, hooks, latest_user_prompt,
};
use hull_core::{ProjectId, RunId, SeatId, ToolSchema};

async fn prepare_session_start(
    runtime: &Runtime,
    activation: &mut generation_activation::GenerationActivation,
) -> Result<(), RuntimeError> {
    let hooks_already_ran = activation.transcript_history.iter().any(|message| {
        message.role() == Role::HookNote
            && message.content().iter().any(|block| {
                matches!(
                    block,
                    ContentBlock::Text { text } if text.starts_with("SessionStart:")
                )
            })
    });
    if let Some(paths) = runtime.hook_paths_for_run(activation.context.project())
        && !hooks_already_ran
    {
        let event_matcher = if activation.retry_interrupted {
            "resume"
        } else {
            "startup"
        };
        let hook_messages = runtime
            .run_session_start_hooks(
                paths,
                &activation.context,
                activation.attempt,
                event_matcher,
                activation.cancellation.clone(),
            )
            .await?;
        for _ in 0..=hook_messages.len() {
            activation.prior_transcript_sequence =
                activation.prior_transcript_sequence.saturating_add(1);
        }
        activation.transcript_history.extend(hook_messages);
    } else if hooks_already_ran && !has_hook_completion(&activation.transcript_history) {
        let notice = Message::new(
            MessageId::new(),
            Role::System,
            vec![ContentBlock::Text {
                text: "The SessionStart hook event was interrupted. Hull did not replay completed or remaining handlers because external outcomes may be uncertain.".to_owned(),
            }],
        );
        runtime
            .persist_transcript(activation.run, activation.attempt, notice.clone())
            .await?;
        activation.prior_transcript_sequence =
            activation.prior_transcript_sequence.saturating_add(1);
        activation.transcript_history.push(notice);
    }

    Ok(())
}

pub(super) async fn prepare(
    runtime: &Runtime,
    activation: &mut generation_activation::GenerationActivation,
) -> Result<(Option<String>, Option<RuntimeError>), RuntimeError> {
    prepare_session_start(runtime, activation).await?;

    let mut prompt_veto = None;
    let mut pre_dispatch_error = None;
    if let Some(paths) = runtime.hook_paths_for_run(activation.context.project()) {
        let prompt = latest_user_prompt(&activation.messages);
        if let Some(prompt) = prompt {
            match runtime
                .run_user_prompt_submit_hooks(
                    paths,
                    &activation.context,
                    activation.attempt,
                    prompt,
                    activation.cancellation.clone(),
                )
                .await
            {
                Ok((hook_messages, decision)) => {
                    for _ in 0..=hook_messages.len() {
                        activation.prior_transcript_sequence =
                            activation.prior_transcript_sequence.saturating_add(1);
                    }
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
                        runtime
                            .persist_transcript(activation.run, activation.attempt, message.clone())
                            .await?;
                        activation.prior_transcript_sequence =
                            activation.prior_transcript_sequence.saturating_add(1);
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
    project: Option<ProjectId>,
    run: RunId,
    has_tools: bool,
    dispatch_ready: bool,
    owner: SeatId,
) -> Result<Vec<ToolSchema>, RuntimeError> {
    let Some(project) = project else {
        let mut schemas = if has_tools {
            crate::tools::host::tool_schemas()
        } else {
            Vec::new()
        };
        if has_tools
            && let Some(tool) = runtime.inner.tools.get(&(None, "skill".to_owned()))
            && matches!(
                tool.backend,
                crate::ToolBackend::Skill {
                    project_root: None,
                    ..
                }
            )
        {
            schemas.push(tool.schema().clone());
        }
        return Ok(schemas);
    };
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
        runtime
            .active_project_lead_matches(project, run, owner)
            .await?
    } else {
        false
    };
    let project_has_skill = runtime
        .inner
        .project_host_contexts
        .read()
        .is_ok_and(|contexts| {
            contexts.get(&project).is_some_and(|context| {
                context
                    .tools
                    .get("skill")
                    .is_some_and(|tool| matches!(tool.backend, crate::ToolBackend::Skill { .. }))
            })
        });
    let mut tool_schemas = runtime
        .inner
        .tools
        .iter()
        .filter(|_| has_tools)
        .filter(|((tool_project, _), _)| tool_project.is_none() || *tool_project == Some(project))
        .filter(|(_, registration)| {
            (registration.backend.requires_project_lead().is_none() || project_lead_matches)
                && !(project_has_skill
                    && matches!(registration.backend, crate::ToolBackend::Skill { .. }))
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
