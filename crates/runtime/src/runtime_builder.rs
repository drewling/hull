use super::tools::{close_logged, connect_mcp_servers};
use super::{
    ContentHash, McpServerRegistration, McpSession, ProviderRegistration, Route, Runtime,
    RuntimeError, RuntimeInner, Store, ToolBackend, ToolRegistration, ask_user, hooks,
    project_edit, shell, todo,
};
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, Mutex, RwLock},
};
use tokio::sync::{Mutex as AsyncMutex, broadcast};

fn ensure_project_tool_names_do_not_collide(
    tool_map: &HashMap<(Option<super::ProjectId>, String), ToolRegistration>,
) -> Result<(), RuntimeError> {
    if tool_map.iter().any(|((project, name), host)| {
        project.is_none()
            && tool_map.iter().any(|((scope, other), scoped)| {
                scope.is_some()
                    && name == other
                    && !(name == "skill"
                        && host.skill_user_root.is_some()
                        && scoped.skill_user_root.is_some())
            })
    }) {
        return Err(RuntimeError::InvalidToolRegistration);
    }
    Ok(())
}

impl Runtime {
    /// Opens local data without initializing providers, MCP servers or tools.
    /// Call [`Self::pin_project_roots`] before accepting work on saved projects.
    ///
    /// # Errors
    /// Returns an error if the Store cannot be opened.
    pub async fn open_local(data_dir: &std::path::Path) -> Result<Self, RuntimeError> {
        let data_dir = data_dir.to_path_buf();
        tokio::task::spawn_blocking(move || {
            let store = Store::open(data_dir.join("hull.sqlite"))?;
            Self::new(store, data_dir.join("artifacts"), Vec::new(), Vec::new())
        })
        .await
        .map_err(RuntimeError::StoreWorkerFailedCause)?
    }

    /// Constructs a Runtime over a real Store, approved routes, provider adapters and artifact root.
    ///
    /// Duplicate route IDs or provider IDs are rejected. The artifact root is owned by the caller
    /// and must be a private application data directory.
    ///
    /// # Errors
    ///
    /// Returns [`RuntimeError::UnknownRoute`] when route or provider registrations contain
    /// duplicate IDs.
    pub fn new(
        store: Store,
        artifact_root: impl Into<PathBuf>,
        routes: Vec<Route>,
        providers: Vec<ProviderRegistration>,
    ) -> Result<Self, RuntimeError> {
        Self::new_with_tools(store, artifact_root, routes, providers, Vec::new(), None)
    }

    /// Constructs a Runtime with immutable host-registered tools behind its sole dispatch broker.
    ///
    /// Call [`Self::pin_project_roots`] before accepting work on existing projects. Async host
    /// constructors perform this startup step automatically.
    ///
    /// Tool implementations receive only a scoped invocation and cancellation token. The Runtime
    /// commits effect intent and dispatch admission before invoking them. When the captured shell
    /// environment is absent, child processes cannot start; unrelated tools remain available.
    ///
    /// # Errors
    ///
    /// Returns an error when routes, providers, or tool registrations contain duplicate or invalid
    /// identities, or when a registered tool schema uses constraints Runtime cannot enforce.
    pub fn new_with_tools(
        store: Store,
        artifact_root: impl Into<PathBuf>,
        routes: Vec<Route>,
        providers: Vec<ProviderRegistration>,
        tools: Vec<ToolRegistration>,
        shell_environment: Option<crate::ShellEnvironment>,
    ) -> Result<Self, RuntimeError> {
        Self::build_with_sessions(
            store,
            artifact_root,
            routes,
            providers,
            tools,
            Vec::new(),
            None,
            shell_environment,
        )
    }

    /// Connects project-scoped MCP servers and registers their discovered tools behind the
    /// Runtime's existing durable effect broker. Session handles remain private to Runtime.
    /// Stdio servers require the captured shell environment; HTTP servers do not.
    ///
    /// # Errors
    /// Returns an error if Runtime construction fails. A server that cannot connect or discover
    /// tools is skipped and reported by [`Runtime::project_mcp_failures`]; it does not alone fail
    /// construction or disable healthy servers.
    pub async fn new_with_mcp_servers(
        store: Store,
        artifact_root: impl Into<PathBuf>,
        routes: Vec<Route>,
        providers: Vec<ProviderRegistration>,
        tools: Vec<ToolRegistration>,
        servers: Vec<McpServerRegistration>,
        shell_environment: Option<crate::ShellEnvironment>,
    ) -> Result<Self, RuntimeError> {
        Self::new_with_mcp_servers_and_hooks(
            store,
            artifact_root,
            routes,
            providers,
            tools,
            servers,
            None,
            shell_environment,
        )
        .await
    }

    pub(crate) async fn new_with_mcp_servers_and_hooks(
        store: Store,
        artifact_root: impl Into<PathBuf>,
        routes: Vec<Route>,
        providers: Vec<ProviderRegistration>,
        mut tools: Vec<ToolRegistration>,
        servers: Vec<McpServerRegistration>,
        hook_config_paths: Option<hooks::HookConfigPaths>,
        shell_environment: Option<crate::ShellEnvironment>,
    ) -> Result<Self, RuntimeError> {
        let (connected, failures) = connect_mcp_servers(
            servers,
            shell_environment.as_ref(),
            tokio_util::sync::CancellationToken::new(),
        )
        .await;
        let mut failures: HashMap<super::ProjectId, Vec<super::McpServerFailure>> = failures
            .into_iter()
            .fold(HashMap::new(), |mut failures, (project, failure)| {
                failures.entry(project).or_default().push(failure);
                failures
            });
        let mut sessions = Vec::with_capacity(connected.len());
        let host_schemas = super::tools::host::tool_schemas();
        for entry in connected {
            let project = entry.session.key().project();
            let collision = entry.catalog.tools.iter().any(|schema| {
                host_schemas.iter().any(|host| host.name == schema.name)
                    || schema.name == "github_skill_install"
                    || schema.name == "project.ask_user"
                    || schema.name == "todo"
                    || tools.iter().any(|tool| {
                        tool.schema().name == schema.name
                            && (tool.project_scope().is_none()
                                || tool.project_scope() == Some(project))
                    })
            });
            if collision {
                failures
                    .entry(project)
                    .or_default()
                    .push(super::McpServerFailure {
                        server: entry.session.key().server().to_owned(),
                        reason: "tool name conflicts with another tool".into(),
                    });
                close_logged(std::slice::from_ref(&entry.session)).await;
                continue;
            }
            tools.extend(entry.catalog.tools.into_iter().map(|schema| {
                ToolRegistration::mcp(
                    project,
                    entry.session.clone(),
                    entry.catalog.revision.clone(),
                    schema,
                )
            }));
            sessions.push(entry.session);
        }
        match Self::build_with_sessions(
            store,
            artifact_root,
            routes,
            providers,
            tools,
            sessions.clone(),
            hook_config_paths,
            shell_environment,
        ) {
            Ok(runtime) => {
                if let Err(error) = runtime.pin_project_roots().await {
                    if let Err(shutdown_error) = runtime.shutdown(crate::ShutdownMode::Drain).await
                    {
                        tracing::warn!(%shutdown_error, "could not drain runtime after project root pin failure");
                    }
                    return Err(error);
                }
                *runtime
                    .inner
                    .mcp_failures
                    .write()
                    .map_err(|_| RuntimeError::StoreWorkerFailed)? = failures;
                Ok(runtime)
            }
            Err(error) => {
                close_logged(&sessions).await;
                Err(error)
            }
        }
    }

    #[expect(
        clippy::too_many_lines,
        reason = "Runtime construction validates and installs one cohesive set of registries and shared services."
    )]
    fn build_with_sessions(
        store: Store,
        artifact_root: impl Into<PathBuf>,
        routes: Vec<Route>,
        providers: Vec<ProviderRegistration>,
        tools: Vec<ToolRegistration>,
        mcp_sessions: Vec<Arc<McpSession>>,
        hook_config_paths: Option<hooks::HookConfigPaths>,
        shell_environment: Option<crate::ShellEnvironment>,
    ) -> Result<Self, RuntimeError> {
        let artifact_root = artifact_root.into();
        let mut tools = tools;
        let hull_seat = store.hull_seat_id();
        let store = Arc::new(Mutex::new(Some(store)));
        let store_workers = tokio_util::task::TaskTracker::new();
        // A closed tracker still accepts new tasks; wait() then acts as an idle barrier.
        store_workers.close();
        let (changes, _) = broadcast::channel(super::PROVISIONAL_CAPACITY);
        tools.push(ask_user::tool_registration(
            store.clone(),
            store_workers.clone(),
            changes.clone(),
        )?);
        tools.push(todo::tool_registration(
            store.clone(),
            store_workers.clone(),
            changes.clone(),
        )?);
        let mut route_map = HashMap::new();
        for route in routes {
            if route_map.insert(route.id.clone(), route).is_some() {
                return Err(RuntimeError::UnknownRoute);
            }
        }
        let mut provider_map = HashMap::new();
        for provider in providers {
            if provider_map.insert(provider.id.clone(), provider).is_some() {
                return Err(RuntimeError::UnknownRoute);
            }
        }
        let mut tool_map = HashMap::new();
        for tool in tools {
            let schema = tool.schema();
            let schema_bytes = serde_json::to_vec(&schema.schema)
                .map_err(|_| RuntimeError::InvalidToolRegistration)?;
            let name = schema.name.clone();
            let key = (tool.project_scope(), name.clone());
            let mcp_tool = matches!(&tool.backend, ToolBackend::Mcp { .. });
            if name.trim().is_empty()
                || matches!(
                    name.as_str(),
                    "list_projects" | "answer_decision" | "github_skill_install"
                )
                || matches!(
                    name.as_str(),
                    "project.list_dir"
                        | "project.create_pod"
                        | "project.rename_seat"
                        | "project.create_slice"
                        | "project.create_mission"
                        | "project.create_seat"
                )
                || schema.version == 0
                || schema.schema_hash != ContentHash::sha256(&schema_bytes)
                || !schema.schema.is_object()
                || (!mcp_tool && !super::tool_schema::supported_host_tool_schema(&schema.schema))
                || tool_map.insert(key, tool).is_some()
            {
                return Err(RuntimeError::InvalidToolRegistration);
            }
        }
        ensure_project_tool_names_do_not_collide(&tool_map)?;
        let (admitted, _) = broadcast::channel(super::PROVISIONAL_CAPACITY);
        Ok(Self {
            inner: Arc::new(RuntimeInner {
                hull_seat,
                store,
                artifact_root: artifact_root.clone(),
                shell_environment,
                hook_config_paths,
                host_project: Mutex::new(None),
                route_registry: RwLock::new(super::RouteRegistry {
                    routes: route_map,
                    providers: provider_map,
                    host_settings: None,
                }),
                provider_config_writes: Mutex::new(()),
                skill_config_lock: Arc::new(Mutex::new(())),
                provider_rate_limits: Mutex::new(HashMap::new()),
                tools: tool_map,
                project_host_contexts: RwLock::new(HashMap::new()),
                mcp_failures: RwLock::new(HashMap::new()),
                project_context_registration_gates: AsyncMutex::new(HashMap::new()),
                project_mutation_lock: Arc::new(Mutex::new(())),
                project_roots: Mutex::new(HashMap::new()),
                project_team_definition_issues: Mutex::new(HashMap::new()),
                project_file_reads: Mutex::new(project_edit::ReadLedger::default()),
                mcp_sessions,
                store_workers,
                active: Mutex::new(HashMap::new()),
                queued_seat_messages: Mutex::new(HashMap::new()),
                admitted,
                changes,
                tool_activity: Arc::new(super::tool_activity::ToolActivityRegistry::default()),
                run_registered: tokio::sync::Notify::new(),
                routine_scheduler_changed: Arc::new(tokio::sync::Notify::new()),
                routine_scheduler_task: Mutex::new(None),
                routine_scheduler_stop: tokio_util::sync::CancellationToken::new(),
                shutting_down: Mutex::new(false),
                operations: tokio_util::task::TaskTracker::new(),
                shell_tasks: Arc::new(shell::ShellTasks::default()),
            }),
        })
    }
}
