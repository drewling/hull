use super::{
    ContentHash, McpServerRegistration, McpSession, McpTransportConfig, ProviderRegistration,
    Route, Runtime, RuntimeError, RuntimeInner, Store, ToolBackend, ToolRegistration, ask_user,
    close_mcp_sessions, hooks, project_edit, shell, store_workers::StoreWorkerPool, terminal, todo,
};
use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::{
        Arc, Mutex, RwLock,
        atomic::{AtomicBool, AtomicUsize},
    },
};
use tokio::sync::{Mutex as AsyncMutex, Semaphore, broadcast};
use tokio_util::sync::CancellationToken;

fn ensure_project_tool_names_do_not_collide(
    tool_map: &HashMap<(Option<super::ProjectId>, String), ToolRegistration>,
) -> Result<(), RuntimeError> {
    if tool_map.keys().any(|(project, name)| {
        project.is_none()
            && tool_map
                .keys()
                .any(|(scope, other)| scope.is_some() && name == other)
    }) {
        return Err(RuntimeError::InvalidToolRegistration);
    }
    Ok(())
}

impl Runtime {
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
        Self::new_with_tools(store, artifact_root, routes, providers, Vec::new())
    }

    /// Constructs a Runtime with immutable host-registered tools behind its sole dispatch broker.
    ///
    /// Tool implementations receive only a scoped invocation and cancellation token. The Runtime
    /// commits effect intent and dispatch admission before invoking them.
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
    ) -> Result<Self, RuntimeError> {
        Self::build_with_sessions(
            store,
            artifact_root,
            routes,
            providers,
            tools,
            Vec::new(),
            None,
        )
    }

    /// Connects project-scoped MCP servers and registers their discovered tools behind the
    /// Runtime's existing durable effect broker. Session handles remain private to Runtime.
    ///
    /// # Errors
    /// Returns an error if a server cannot connect or discover tools, or if Runtime registrations
    /// contain duplicate or invalid identities.
    pub async fn new_with_mcp_servers(
        store: Store,
        artifact_root: impl Into<PathBuf>,
        routes: Vec<Route>,
        providers: Vec<ProviderRegistration>,
        tools: Vec<ToolRegistration>,
        servers: Vec<McpServerRegistration>,
    ) -> Result<Self, RuntimeError> {
        Self::new_with_mcp_servers_and_hooks(
            store,
            artifact_root,
            routes,
            providers,
            tools,
            servers,
            None,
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
    ) -> Result<Self, RuntimeError> {
        let mut sessions = Vec::with_capacity(servers.len());
        let mut session_keys = HashSet::new();
        for registration in servers {
            if !session_keys.insert(registration.key.clone()) {
                let _ = close_mcp_sessions(&sessions).await;
                return Err(RuntimeError::McpSetup);
            }
            let connected = match registration.transport {
                McpTransportConfig::Stdio(server) => {
                    McpSession::connect_stdio(registration.key, server, CancellationToken::new())
                        .await
                }
                McpTransportConfig::StreamableHttp {
                    endpoint,
                    bearer_token,
                } => {
                    McpSession::connect_http(
                        registration.key,
                        endpoint,
                        bearer_token,
                        CancellationToken::new(),
                    )
                    .await
                }
            };
            let Ok(session) = connected else {
                let _ = close_mcp_sessions(&sessions).await;
                return Err(RuntimeError::McpSetup);
            };
            let session = Arc::new(session);
            let Ok(schemas) = session.discover_tools().await else {
                let _ = session.close().await;
                let _ = close_mcp_sessions(&sessions).await;
                return Err(RuntimeError::McpSetup);
            };
            let Ok(catalog_bytes) = serde_json::to_vec(&schemas) else {
                let _ = session.close().await;
                let _ = close_mcp_sessions(&sessions).await;
                return Err(RuntimeError::InvalidToolRegistration);
            };
            let catalog_revision = ContentHash::sha256(&catalog_bytes);
            let project = session.key().project();
            tools.extend(schemas.into_iter().map(|schema| {
                ToolRegistration::mcp(project, session.clone(), catalog_revision.clone(), schema)
            }));
            sessions.push(session);
        }
        match Self::build_with_sessions(
            store,
            artifact_root,
            routes,
            providers,
            tools,
            sessions.clone(),
            hook_config_paths,
        ) {
            Ok(runtime) => Ok(runtime),
            Err(error) => {
                let _ = close_mcp_sessions(&sessions).await;
                Err(error)
            }
        }
    }

    #[allow(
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
    ) -> Result<Self, RuntimeError> {
        let artifact_root = artifact_root.into();
        let mut tools = tools;
        let store = Arc::new(Mutex::new(Some(store)));
        let store_workers = Arc::new(StoreWorkerPool::new(super::STORE_CONCURRENCY));
        tools.push(ask_user::tool_registration(
            store.clone(),
            store_workers.clone(),
            artifact_root.clone(),
        )?);
        tools.push(todo::tool_registration(
            store.clone(),
            store_workers.clone(),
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
        let (provisional, _) = broadcast::channel(super::PROVISIONAL_CAPACITY);
        let (admitted, _) = broadcast::channel(super::PROVISIONAL_CAPACITY);
        let (host_conversation_provisional, _) = broadcast::channel(super::PROVISIONAL_CAPACITY);
        Ok(Self {
            inner: Arc::new(RuntimeInner {
                store,
                artifact_root: artifact_root.clone(),
                hook_config_paths,
                host_project: Mutex::new(None),
                route_registry: RwLock::new(super::RouteRegistry {
                    routes: route_map,
                    providers: provider_map,
                    host_settings: None,
                }),
                provider_rate_limits: Mutex::new(HashMap::new()),
                tools: tool_map,
                project_host_contexts: RwLock::new(HashMap::new()),
                project_context_registration_gates: AsyncMutex::new(HashMap::new()),
                project_file_reads: Mutex::new(project_edit::ReadLedger::default()),
                mcp_sessions,
                mcp_session_ids: Mutex::new(HashMap::new()),
                store_workers,
                active: Mutex::new(HashMap::new()),
                runtime_epoch: super::CommandId::new(),
                active_control: Mutex::new(HashMap::new()),
                issued_control_leases: Mutex::new(HashMap::new()),
                seat_control_observations: Mutex::new(HashMap::new()),
                reservations: Mutex::new(HashSet::new()),
                user_model_rewrites: Mutex::new(HashSet::new()),
                provisional,
                admitted,
                host_conversation_provisional,
                tool_activity: Arc::new(super::tool_activity::ToolActivityRegistry::default()),
                shutting_down: AtomicBool::new(false),
                changed: tokio::sync::Notify::new(),
                routine_scheduler_changed: Arc::new(tokio::sync::Notify::new()),
                routine_scheduler_task: Mutex::new(None),
                routine_scheduler_clock: Mutex::new(None),
                active_public_operations: AtomicUsize::new(0),
                admission_gate: Mutex::new(()),
                terminals: Arc::new(terminal::TerminalRuntime::default()),
                shell_tasks: Arc::new(shell::ShellTasks::default()),
                terminal_input_gate: AsyncMutex::new(()),
                terminal_input_queue: Semaphore::new(16),
                #[cfg(target_os = "macos")]
                voice: super::voice::VoiceRuntime::new(&artifact_root),
                #[cfg(test)]
                checkpoint_after_write_hook: Mutex::new(None),
                #[cfg(test)]
                checkpoint_after_verify_hook: Mutex::new(None),
                #[cfg(test)]
                wake_after_claim_hook: Mutex::new(None),
                #[cfg(test)]
                cli_task_created_hook: Mutex::new(None),
                #[cfg(test)]
                cancel_after_provider_stop_hook: Mutex::new(None),
                #[cfg(test)]
                generation_after_provider_stop_hook: Mutex::new(None),
            }),
        })
    }
}
