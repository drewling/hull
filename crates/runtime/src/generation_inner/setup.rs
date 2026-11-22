use crate::{Runtime, RuntimeError, generation_activation, hooks, latest_user_prompt};
use hull_core::{ProjectId, ToolSchema};

async fn prepare_session_start(
    runtime: &Runtime,
    activation: &mut generation_activation::GenerationActivation,
) -> Result<(), RuntimeError> {
    if let Some(paths) = runtime.hook_paths_for_run(activation.context.project()) {
        let hook_messages = runtime
            .run_session_start_hooks(
                paths,
                &activation.context,
                activation.attempt,
                "startup",
                activation.cancellation.clone(),
            )
            .await?;
        for _ in 0..=hook_messages.len() {
            activation.prior_transcript_sequence =
                activation.prior_transcript_sequence.saturating_add(1);
        }
        activation.transcript_history.extend(hook_messages);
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
    dispatch_ready: bool,
) -> Result<Vec<ToolSchema>, RuntimeError> {
    let github_skill_install_enabled = match runtime.github_skill_agent_install_enabled().await {
        Ok(enabled) => enabled && runtime.github_skill_install_consumer_attached(),
        Err(error) => {
            tracing::warn!(%error, "GitHub skill install setting unavailable; omitting agent tool");
            false
        }
    };
    let Some(project) = project else {
        let mut schemas = crate::tools::host::tool_schemas();
        for name in ["project.ask_user", "todo"] {
            if let Some(tool) = runtime.inner.tools.get(&(None, name.to_owned())) {
                schemas.push(tool.schema().clone());
            }
        }
        if let Some(tool) = runtime.inner.tools.get(&(None, "skill".to_owned()))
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
        for name in ["web_search", "web_fetch"] {
            if let Some(tool) = runtime.inner.tools.get(&(None, name.to_owned()))
                && matches!(tool.backend, crate::ToolBackend::BuiltinWeb(_))
            {
                schemas.push(tool.schema().clone());
            }
        }
        if github_skill_install_enabled
            && let Some(tool) = runtime
                .inner
                .tools
                .get(&(None, "github_skill_install".to_owned()))
        {
            schemas.push(tool.schema().clone());
        }
        return Ok(schemas);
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
        .filter(|((tool_project, _), _)| tool_project.is_none() || *tool_project == Some(project))
        .filter(|(_, registration)| {
            !(project_has_skill && matches!(registration.backend, crate::ToolBackend::Skill { .. }))
                && (github_skill_install_enabled
                    || !matches!(registration.backend, crate::ToolBackend::GitHubSkillInstall))
        })
        .map(|(_, registration)| registration)
        .map(|registration| registration.schema().clone())
        .collect::<Vec<_>>();
    if let Ok(contexts) = runtime.inner.project_host_contexts.read()
        && let Some(context) = contexts.get(&project)
    {
        tool_schemas.extend(
            context
                .tools
                .values()
                .filter(|registration| {
                    let crate::ToolBackend::BuiltinWeb(project) = &registration.backend else {
                        return true;
                    };
                    !runtime.inner.tools.get(&(None, registration.schema().name.clone())).is_some_and(|global| {
                        matches!(&global.backend, crate::ToolBackend::BuiltinWeb(host) if std::sync::Arc::ptr_eq(host, project))
                    })
                })
                .map(|registration| registration.schema().clone()),
        );
    }
    for schema in crate::tools::host::tool_schemas()
        .into_iter()
        .filter(|schema| schema.name != "send_message")
    {
        if !tool_schemas
            .iter()
            .any(|existing| existing.name == schema.name)
        {
            tool_schemas.push(schema);
        }
    }
    if dispatch_ready
        && !tool_schemas.iter().any(|schema| schema.name == "skill")
        && let Some(registration) = runtime.project_skill_registration(project).await
    {
        tool_schemas.push(registration.schema().clone());
    }
    tool_schemas.sort_by(|left, right| left.name.cmp(&right.name));
    Ok(tool_schemas)
}

#[cfg(test)]
mod tests {
    use super::prepare_tool_schemas;
    use crate::{Runtime, ShutdownMode};
    use hull_core::ProjectId;
    use hull_providers::Route;
    use hull_store::Store;
    use tempfile::TempDir;

    #[tokio::test]
    async fn agent_install_toggle_changes_hull_and_project_schemas_without_rebuilding_runtime() {
        let scratch = TempDir::new().unwrap();
        let runtime = Runtime::new(
            Store::open(scratch.path().join("hull.sqlite")).unwrap(),
            scratch.path().join("artifacts"),
            Vec::<Route>::new(),
            Vec::new(),
        )
        .unwrap();
        let project = ProjectId::new();

        for scope in [None, Some(project)] {
            let schemas = prepare_tool_schemas(&runtime, scope, false).await.unwrap();
            assert!(
                !schemas
                    .iter()
                    .any(|schema| schema.name == "github_skill_install")
            );
        }

        runtime
            .set_github_skill_agent_install_enabled(true)
            .await
            .unwrap();
        for scope in [None, Some(project)] {
            let schemas = prepare_tool_schemas(&runtime, scope, false).await.unwrap();
            assert!(
                !schemas
                    .iter()
                    .any(|schema| schema.name == "github_skill_install")
            );
        }
        let _requests = runtime.take_github_skill_install_requests().unwrap();
        for scope in [None, Some(project)] {
            let schemas = prepare_tool_schemas(&runtime, scope, false).await.unwrap();
            assert!(
                schemas
                    .iter()
                    .any(|schema| schema.name == "github_skill_install")
            );
        }

        runtime
            .set_github_skill_agent_install_enabled(false)
            .await
            .unwrap();
        for scope in [None, Some(project)] {
            let schemas = prepare_tool_schemas(&runtime, scope, false).await.unwrap();
            assert!(
                !schemas
                    .iter()
                    .any(|schema| schema.name == "github_skill_install")
            );
        }
        runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    }
}
