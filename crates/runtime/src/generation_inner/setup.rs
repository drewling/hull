use crate::{Runtime, RuntimeError, generation_activation, hooks, latest_user_prompt};
use hull_core::{ProjectId, ToolSchema};

pub(super) async fn prepare(
    runtime: &Runtime,
    activation: &mut generation_activation::GenerationActivation,
) -> Result<(Option<String>, Option<RuntimeError>), RuntimeError> {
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

pub(super) async fn host_mcp_tools(
    runtime: &Runtime,
    project: Option<ProjectId>,
) -> Result<Vec<crate::ToolRegistration>, RuntimeError> {
    let Some(project) = project else {
        return Ok(Vec::new());
    };
    runtime.bound_project_root(project).await?;
    let contexts =
        runtime.inner.project_host_contexts.read().map_err(|_| {
            hull_store::StoreError::Persistence(hull_store::PersistenceError::Poisoned)
        })?;
    Ok(contexts.get(&project).into_iter().flat_map(|context| context.tools.values()).filter(|registration| {
        matches!(&registration.backend, crate::ToolBackend::Mcp { project: bound, .. } if *bound == project)
    }).cloned().collect())
}

pub(super) async fn prepare_tool_schemas(
    runtime: &Runtime,
    project: Option<ProjectId>,
    host_mcp_tools: &[crate::ToolRegistration],
    dispatch_ready: bool,
) -> Result<Vec<ToolSchema>, RuntimeError> {
    let github_skill_install_enabled = match runtime.github_skill_agent_install_enabled().await {
        Ok(enabled) => enabled,
        Err(error) => {
            tracing::warn!(%error, "GitHub skill install setting unavailable; omitting agent tool");
            false
        }
    };
    let Some(project) = project else {
        let mut schemas = crate::tools::host::tool_schemas();
        schemas.extend(
            crate::tools::project_scoped_tool_registrations(ProjectId::new())
                .into_iter()
                .map(|tool| tool.schema().clone()),
        );
        for name in ["project.ask_user", "todo"] {
            if let Some(tool) = runtime.inner.tools.get(&(None, name.to_owned())) {
                schemas.push(tool.schema().clone());
            }
        }
        if let Some(tool) = runtime.inner.tools.get(&(None, "skill".to_owned()))
            && tool.skill_user_root.is_some()
            && tool.project_scope().is_none()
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
        if github_skill_install_enabled {
            schemas.push(crate::tools::skill_install::schema());
        }
        if dispatch_ready {
            schemas.extend(
                host_mcp_tools
                    .iter()
                    .map(|registration| registration.schema().clone()),
            );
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
                    .is_some_and(|tool| tool.skill_user_root.is_some())
            })
        });
    let mut tool_schemas = runtime
        .inner
        .tools
        .iter()
        .filter(|((tool_project, _), _)| tool_project.is_none() || *tool_project == Some(project))
        .filter(|(_, registration)| !(project_has_skill && registration.skill_user_root.is_some()))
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
    if github_skill_install_enabled {
        tool_schemas.push(crate::tools::skill_install::schema());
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
            let schemas = prepare_tool_schemas(&runtime, scope, &[], false)
                .await
                .unwrap();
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
            let schemas = prepare_tool_schemas(&runtime, scope, &[], false)
                .await
                .unwrap();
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
            let schemas = prepare_tool_schemas(&runtime, scope, &[], false)
                .await
                .unwrap();
            assert!(
                !schemas
                    .iter()
                    .any(|schema| schema.name == "github_skill_install")
            );
        }
        runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    }
}
