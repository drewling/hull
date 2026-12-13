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

type Instructions = std::collections::BTreeMap<String, std::collections::BTreeSet<String>>;

/// Model-facing schemas and the MCP tool names reachable only through `code_mode`.
#[derive(Default)]
pub(super) struct PreparedTools {
    pub(super) schemas: std::sync::Arc<[ToolSchema]>,
    pub(super) code_tools: Vec<String>,
    /// What the `code_mode` description was built from, so an unchanged catalog keeps it.
    code_inputs: (Vec<ToolSchema>, Instructions),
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
    Ok(PreparedTools {
        schemas: direct.into(),
        code_tools: code_only.iter().map(|schema| schema.name.clone()).collect(),
        code_inputs: (code_only, instructions),
    })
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
            let schemas = prepare_tool_schemas(&runtime, scope, None)
                .await
                .unwrap()
                .schemas;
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
            let schemas = prepare_tool_schemas(&runtime, scope, None)
                .await
                .unwrap()
                .schemas;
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
            let schemas = prepare_tool_schemas(&runtime, scope, None)
                .await
                .unwrap()
                .schemas;
            assert!(
                !schemas
                    .iter()
                    .any(|schema| schema.name == "github_skill_install")
            );
        }
        runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    }

    /// The signature text is rebuilt only when the tools or server guidance behind it changed; the
    /// tool list itself is always read fresh.
    #[tokio::test]
    async fn code_mode_text_is_reused_only_for_an_unchanged_catalog() {
        let scratch = TempDir::new().unwrap();
        let runtime = Runtime::new(
            Store::open(scratch.path().join("hull.sqlite")).unwrap(),
            scratch.path().join("artifacts"),
            Vec::<Route>::new(),
            Vec::new(),
        )
        .unwrap();
        let described = |prepared: &super::PreparedTools| {
            prepared
                .schemas
                .iter()
                .find(|schema| schema.name == "code_mode")
                .unwrap()
                .schema["description"]
                .as_str()
                .unwrap()
                .to_owned()
        };
        let mut previous = prepare_tool_schemas(&runtime, None, None).await.unwrap();
        let fresh = described(&previous);
        let mut marked = previous.schemas.to_vec();
        marked
            .iter_mut()
            .find(|schema| schema.name == "code_mode")
            .unwrap()
            .schema["description"] = "kept".into();
        previous.schemas = marked.into();
        let same = prepare_tool_schemas(&runtime, None, Some(&previous))
            .await
            .unwrap();
        assert_eq!(described(&same), "kept");
        previous
            .code_inputs
            .1
            .insert("old guidance".into(), Default::default());
        let changed = prepare_tool_schemas(&runtime, None, Some(&previous))
            .await
            .unwrap();
        assert_eq!(described(&changed), fresh);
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

        let schemas = prepare_tool_schemas(&runtime, None, None)
            .await
            .unwrap()
            .schemas;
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
