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

/// Model-facing schemas and the MCP tool names reachable only through `code_mode`.
///
/// MCP tools stay out of the direct list so their schemas do not fill every request; the
/// `code_mode` description carries one compact signature per tool instead.
pub(super) async fn prepare_tool_schemas(
    runtime: &Runtime,
    project: Option<ProjectId>,
    dispatch_ready: bool,
) -> Result<(Vec<ToolSchema>, Vec<String>), RuntimeError> {
    let schemas = all_tool_schemas(runtime, project, dispatch_ready).await?;
    let mut mcp_names = std::collections::HashSet::new();
    // Keyed by text: servers run by one program share their guidance.
    // Sorted, because tool registrations come from hash maps and any order change rewrites the
    // provider's cached prefix.
    let mut instructions =
        std::collections::BTreeMap::<String, std::collections::BTreeSet<String>>::new();
    let mut note = |tool: &crate::ToolRegistration| {
        if let crate::ToolBackend::Mcp { session, .. } = &tool.backend {
            mcp_names.insert(tool.schema().name.clone());
            if let Some(text) = session.instructions() {
                instructions
                    .entry(text.to_owned())
                    .or_default()
                    .insert(session.key().server().to_owned());
            }
        }
    };
    runtime
        .inner
        .host_mcp
        .read()
        .map_err(|_| RuntimeError::StoreWorkerFailed)?
        .tools
        .values()
        .for_each(&mut note);
    runtime
        .inner
        .tools
        .iter()
        .filter(|((scope, _), _)| scope.is_none() || *scope == project)
        .for_each(|(_, tool)| note(tool));
    if let (Some(project), Ok(contexts)) = (project, runtime.inner.project_host_contexts.read())
        && let Some(context) = contexts.get(&project)
    {
        context.tools.values().for_each(&mut note);
    }
    let (code_only, mut direct): (Vec<_>, Vec<_>) = schemas
        .into_iter()
        .partition(|schema| mcp_names.contains(&schema.name));
    if let Some(code_mode) = direct.iter_mut().find(|schema| schema.name == "code_mode") {
        *code_mode = crate::tools::code_mode::schema(&code_only, &instructions);
    }
    Ok((
        direct,
        code_only.into_iter().map(|schema| schema.name).collect(),
    ))
}

async fn all_tool_schemas(
    runtime: &Runtime,
    project: Option<ProjectId>,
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
        let host_mcp = runtime
            .inner
            .host_mcp
            .read()
            .map_err(|_| RuntimeError::StoreWorkerFailed)?;
        schemas.extend(host_mcp.tools.values().map(|tool| tool.schema().clone()));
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
        schemas.sort_by(|left, right| left.name.cmp(&right.name));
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
    {
        let host_mcp = runtime
            .inner
            .host_mcp
            .read()
            .map_err(|_| RuntimeError::StoreWorkerFailed)?;
        tool_schemas.extend(host_mcp.tools.values().map(|tool| tool.schema().clone()));
    }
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
            let (schemas, _) = prepare_tool_schemas(&runtime, scope, false).await.unwrap();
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
            let (schemas, _) = prepare_tool_schemas(&runtime, scope, false).await.unwrap();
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
            let (schemas, _) = prepare_tool_schemas(&runtime, scope, false).await.unwrap();
            assert!(
                !schemas
                    .iter()
                    .any(|schema| schema.name == "github_skill_install")
            );
        }
        runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    }

    /// Tool registrations live in hash maps. A process that lists shared-guidance servers in a
    /// different order sends a different tool list, so the provider rewrites its cached prefix.
    #[tokio::test]
    async fn code_mode_lists_servers_in_a_fixed_order_so_the_cached_prefix_survives_restarts() {
        let scratch = TempDir::new().unwrap();
        let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../mcp/tests/fixtures/server.py");
        let names = ["alpha", "bravo", "charlie", "delta", "echo", "foxtrot"];
        let servers = names
            .iter()
            .map(|name| {
                crate::McpServerRegistration::host_stdio(
                    name,
                    hull_core::ContentHash::sha256(name.as_bytes()),
                    hull_mcp::StdioServer {
                        program: "python3".into(),
                        arguments: vec![fixture.clone().into_os_string(), "stdio".into()],
                        working_directory: scratch.path().to_path_buf(),
                        environment: vec![("MCP_TOOL_NAME".into(), (*name).into())],
                    },
                )
            })
            .collect();
        let environment = crate::capture_login_shell_environment(
            std::path::Path::new("/bin/sh"),
            vec![("HOME".into(), scratch.path().as_os_str().to_owned())],
            tokio_util::sync::CancellationToken::new(),
        )
        .await
        .unwrap();
        let runtime = Runtime::new_with_mcp_servers_and_hooks(
            Store::open(scratch.path().join("hull.sqlite")).unwrap(),
            scratch.path().join("artifacts"),
            None,
            Vec::<Route>::new(),
            Vec::new(),
            Vec::new(),
            servers,
            None,
            Some(environment),
        )
        .await
        .unwrap();

        let (schemas, _) = prepare_tool_schemas(&runtime, None, false).await.unwrap();
        let code_mode = schemas
            .iter()
            .find(|schema| schema.name == "code_mode")
            .unwrap();
        let description = code_mode.schema["description"].as_str().unwrap();
        assert!(
            description.contains(&format!("From MCP {}:", names.join(", "))),
            "{description}"
        );
        runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    }
}
