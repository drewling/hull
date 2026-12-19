use crate::{Runtime, RuntimeError, generation_activation, hooks, latest_user_prompt};
use hull_core::{ProjectId, ToolSchema};

pub(super) async fn prepare(
    runtime: &Runtime,
    activation: &mut generation_activation::GenerationActivation,
) -> Result<Option<String>, RuntimeError> {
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
        activation.transcript_history.extend(hook_messages);
    }

    if let Some(paths) = runtime.hook_paths_for_run(activation.context.project())
        && let Some(prompt) = latest_user_prompt(&activation.messages)
    {
        let (messages, decision) = runtime
            .run_user_prompt_submit_hooks(
                paths,
                &activation.context,
                activation.attempt,
                prompt,
                activation.cancellation.clone(),
            )
            .await?;
        activation.transcript_history.extend(messages);
        if let hooks::BeforeDispatchDecision::Veto { reason } = decision {
            return Ok(Some(reason));
        }
    }
    Ok(None)
}

type Instructions = std::collections::BTreeMap<String, std::collections::BTreeSet<String>>;

/// Model-facing schemas and tool names available to `code_mode`.
pub(super) struct PreparedTools {
    pub(super) schemas: std::sync::Arc<[ToolSchema]>,
    pub(super) available_tool_names: Vec<String>,
    /// What the `code_mode` description was built from, so an unchanged catalog keeps it.
    code_inputs: (Vec<ToolSchema>, Instructions),
}

/// Watches mutations that may alter which tools are available to this run.
pub(super) struct ToolCatalogWatch {
    changes: tokio::sync::broadcast::Receiver<crate::RuntimeChange>,
    project: Option<ProjectId>,
}

impl ToolCatalogWatch {
    pub(super) fn new(runtime: &Runtime, project: Option<ProjectId>) -> Self {
        Self {
            changes: runtime.subscribe_changes(),
            project,
        }
    }

    /// A missed change is treated as a change, because the following request must be current.
    pub(super) fn take_changed(&mut self) -> bool {
        use tokio::sync::broadcast::error::TryRecvError;

        let mut changed = false;
        loop {
            match self.changes.try_recv() {
                Ok(crate::RuntimeChange::Tools { project })
                    if project.is_none() || project == self.project =>
                {
                    changed = true;
                }
                Ok(_) => {}
                Err(TryRecvError::Lagged(_)) => changed = true,
                Err(TryRecvError::Empty | TryRecvError::Closed) => break,
            }
        }
        changed
    }
}

/// Rereads settings, projects and registrations on every call, so authorization never rests on an
/// old list; only the `code_mode` signature text is reused when `previous` was built from the same
/// tools and server guidance.
///
/// MCP tools stay out of the direct list so their schemas do not fill every request; the
/// `code_mode` description carries one compact signature per tool instead.
pub(super) async fn prepare_tool_schemas(
    runtime: &Runtime,
    project: Option<ProjectId>,
    previous: Option<&PreparedTools>,
) -> Result<PreparedTools, RuntimeError> {
    // Both read independent local state. Starting a configured server can take a round trip, so
    // do not make a fresh seat wait for the unrelated skill preference first.
    let (github_skill_install_enabled, host_mcp) = tokio::join!(
        runtime.github_skill_agent_install_enabled(),
        runtime.start_host_mcp(),
    );
    let github_skill_install_enabled = match github_skill_install_enabled {
        Ok(enabled) => enabled,
        Err(error) => {
            tracing::warn!(%error, "GitHub skill install setting unavailable; omitting agent tool");
            false
        }
    };
    if let Err(error) = host_mcp {
        tracing::warn!(%error, "local MCP servers did not start; their tools are unavailable");
    }
    let mut tools = runtime.scope_tools(project)?;
    if !github_skill_install_enabled {
        tools.remove("github_skill_install");
    }
    // Project tools can only fail before the user has a project, so Hull chat goes without them.
    if project.is_none() && runtime.list_projects(0, 1).await?.projects.is_empty() {
        tools.retain(|name, tool| match tool.backend {
            crate::ToolBackend::ProjectRequired => false,
            crate::ToolBackend::Lead => !name.starts_with("project."),
            // Host-backed project tools such as project.ask_user work without a project.
            _ => true,
        });
    }
    // Keyed by text: servers run by one program share their guidance. Sorted, so the tool list
    // and the provider's cached prefix stay the same across restarts.
    let mut instructions = Instructions::new();
    let mut code_only = Vec::new();
    let mut direct = Vec::new();
    for tool in tools.into_values() {
        if let crate::ToolBackend::Mcp { session, .. } = &tool.backend {
            if let Some(text) = session.instructions() {
                instructions
                    .entry(text.to_owned())
                    .or_default()
                    .insert(session.key().server().to_owned());
            }
            code_only.push(tool.schema().clone());
        } else {
            direct.push(tool.schema().clone());
        }
    }
    let reusable = previous.filter(|previous| {
        let (schemas, guidance) = &previous.code_inputs;
        *schemas == code_only && *guidance == instructions
    });
    if let Some(code_mode) = direct.iter_mut().find(|schema| schema.name == "code_mode") {
        *code_mode = match reusable.and_then(|previous| {
            previous
                .schemas
                .iter()
                .find(|schema| schema.name == "code_mode")
        }) {
            Some(schema) => schema.clone(),
            None => crate::tools::code_mode::schema(&code_only, &instructions),
        };
    }
    let available_tool_names = direct
        .iter()
        .chain(&code_only)
        .map(|schema| schema.name.clone())
        .collect();
    Ok(PreparedTools {
        schemas: direct.into(),
        available_tool_names,
        code_inputs: (code_only, instructions),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_watch_ignores_another_projects_change_and_keeps_a_matching_change() {
        let (changes, receiver) = tokio::sync::broadcast::channel(4);
        let project = ProjectId::new();
        let mut watch = ToolCatalogWatch {
            changes: receiver,
            project: Some(project),
        };
        drop(changes.send(crate::RuntimeChange::Tools {
            project: Some(ProjectId::new()),
        }));
        assert!(!watch.take_changed());

        drop(changes.send(crate::RuntimeChange::Tools { project: None }));
        assert!(watch.take_changed());
    }
}
