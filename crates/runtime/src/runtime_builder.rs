use super::tools::{close_logged, connect_mcp_servers};
use super::{
    ActiveRun, ContentHash, McpServerFailure, McpServerRegistration, McpSession,
    ProjectHostContext, ProjectId, ProjectTeamDefinitionIssueKind, ProviderRegistration,
    QueuedSeatMessages, Route, RouteId, RouteRegistry, RunId, Runtime, RuntimeChange, RuntimeError,
    SeatId, SeatKey, ShellEnvironmentState, Store, ToolBackend, ToolRegistration, ask_user, hooks,
    project_edit, project_root, shell, todo, tool_activity,
};
use hull_providers::ProviderRateLimitWindow;
use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::{Arc, Mutex, RwLock},
};
use tokio::sync::{Mutex as AsyncMutex, broadcast};
use tokio_util::sync::CancellationToken;

pub(super) struct RuntimeInner {
    pub(super) hull_seat: SeatId,
    pub(super) store: Arc<Mutex<Option<Store>>>,
    pub(super) artifact_root: PathBuf,
    pub(super) data_dir: Option<PathBuf>,
    pub(super) shell_environment: ShellEnvironmentState,
    pub(super) hook_config_paths: Option<hooks::HookConfigPaths>,
    pub(super) hook_config_cache: Arc<Mutex<hooks::HookConfigCache>>,
    /// Each seat chat's `SessionStart` context; None once the chat was cleared.
    pub(super) session_starts: Mutex<HashMap<SeatId, Option<crate::hook_runtime::SessionContext>>>,
    pub(super) host_project: Mutex<Option<ProjectId>>,
    pub(super) route_registry: RwLock<RouteRegistry>,
    pub(super) provider_config_writes: Mutex<()>,
    /// One profile rewrite can prepare evidence and call a provider at a time.
    /// Serializes profile rewrites and holds the last revision one was attempted for.
    pub(super) user_profile_rewrite_gate: AsyncMutex<Option<u64>>,
    pub(super) skill_config_lock: Arc<Mutex<()>>,
    pub(super) discovered_github_skills: RwLock<
        HashMap<
            crate::skills::discovery::GitHubSkillCandidateIdentity,
            crate::skills::discovery::GitHubSkillCandidate,
        >,
    >,
    pub(super) provider_rate_limits: Mutex<HashMap<RouteId, Vec<ProviderRateLimitWindow>>>,
    /// The latest usage reading per seat and the run it came from.
    pub(super) context_usage: Mutex<HashMap<SeatId, (RunId, crate::ContextUsageState)>>,
    pub(super) compactions: Mutex<HashMap<SeatId, Arc<crate::manual_compaction::CompactionEntry>>>,
    /// The revision of a plan this run was actually shown, keyed by target seat.
    pub(super) displayed_todo_revisions: Mutex<HashMap<(RunId, SeatId), u64>>,
    pub(super) code_outputs: Mutex<crate::tools::code_mode::OutputCache>,
    pub(super) tools: HashMap<(Option<ProjectId>, String), ToolRegistration>,
    pub(super) host_mcp: RwLock<crate::HostMcpContext>,
    pub(super) host_mcp_mutation_gate: tokio::sync::Semaphore,
    pub(super) project_host_contexts: RwLock<HashMap<ProjectId, ProjectHostContext>>,
    pub(super) mcp_failures: RwLock<HashMap<Option<ProjectId>, Vec<McpServerFailure>>>,
    pub(super) project_context_registration_gates:
        AsyncMutex<HashMap<ProjectId, std::sync::Weak<tokio::sync::Semaphore>>>,
    pub(super) project_mutation_lock: Arc<Mutex<()>>,
    pub(super) project_roots: Mutex<HashMap<ProjectId, Arc<project_root::PinnedRoot>>>,
    pub(super) project_team_definition_issues:
        Mutex<HashMap<ProjectId, ProjectTeamDefinitionIssueKind>>,
    /// Team-file bytes Hull last read in sync with the store or wrote itself; a file with other
    /// bytes was hand-edited.
    pub(super) project_file_reads: Mutex<project_edit::ReadLedger>,
    pub(super) file_claims: Mutex<crate::file_claims::FileClaims>,
    pub(super) mcp_sessions: Vec<Arc<McpSession>>,
    pub(super) store_workers: tokio_util::task::TaskTracker,
    pub(super) pending_summaries: Mutex<
        HashMap<
            crate::generation_inner::compaction::SummarySeat,
            crate::generation_inner::compaction::PendingSummary,
        >,
    >,
    pub(super) active: Mutex<HashMap<RunId, Arc<ActiveRun>>>,
    /// Messages answered beside a turn, with their answers, that the seat has yet to read.
    pub(super) side_replies: Mutex<HashMap<SeatKey, crate::side_reply::UnreadReplies>>,
    pub(super) queued_seat_messages: Mutex<HashMap<SeatKey, QueuedSeatMessages>>,
    /// Saved messages waiting for their seat's delivery worker, oldest first. A seat has an entry
    /// only while a worker is draining it.
    pub(super) seat_deliveries:
        Mutex<HashMap<SeatId, std::collections::VecDeque<hull_store::PendingMessage>>>,
    /// Serializes seat-message admission against a project stop snapshot.
    pub(super) seat_submission_gate: tokio::sync::Mutex<()>,
    pub(super) changes: broadcast::Sender<RuntimeChange>,
    pub(super) tool_activity: Arc<tool_activity::ToolActivityRegistry>,
    /// Unset means the network is taken to be up.
    pub(super) network_path: std::sync::OnceLock<tokio::sync::watch::Receiver<bool>>,
    /// Wakes `shutdown` when a run registers, so a cancelling shutdown can cancel it too.
    pub(super) run_registered: tokio::sync::Notify,
    pub(super) routine_scheduler_changed: Arc<crate::routine_scheduler_task::SchedulerSignal>,
    pub(super) routine_scheduler_task: Mutex<Option<tokio::task::JoinHandle<()>>>,
    /// The host contexts supplied by the app. Shell completions may start the scheduler before
    /// the app has restored its projects, so a later app start upgrades this slot in place.
    pub(super) routine_scheduler_contexts:
        Mutex<Option<std::sync::Weak<crate::ProjectRuntimeContexts>>>,
    /// Cancelled once by shutdown; the routine scheduler, its profile rewrite and shell result
    /// retries stop on it.
    pub(super) shutdown: CancellationToken,
    /// Admission closes under this lock; the tracker holds every admitted operation and turn.
    pub(super) shutting_down: Mutex<Option<crate::ShutdownMode>>,
    pub(super) operations: tokio_util::task::TaskTracker,
    pub(super) shell_tasks: Arc<shell::ShellTasks>,
    pub(super) resized_images: Arc<Mutex<crate::request_images::ResizedImages>>,
}

impl Runtime {
    /// Publishes a captured login-shell environment without guessing process settings.
    ///
    /// Host MCP startup may already have observed that local servers could not start without an
    /// environment. Make its existing deferred-start path try again on the next run.
    pub fn replace_shell_environment(&self, environment: crate::ShellEnvironment) {
        // Keep this lock order aligned with the final refresh check, so a refresh that began
        // without an environment cannot clear the pending bit after a successful capture.
        let mut host_mcp = self
            .inner
            .host_mcp
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if self.inner.shell_environment.replace(environment) {
            host_mcp.start_pending = true;
        }
    }

    /// The login-shell environment as it is now; [`Self::shell_environment`] captures it.
    #[must_use]
    pub fn shell_environment_state(&self) -> &crate::ShellEnvironmentState {
        &self.inner.shell_environment
    }

    /// Opens local data without initializing providers, MCP servers or tools.
    /// Call [`Self::pin_project_roots`] before accepting work on saved projects.
    ///
    /// # Errors
    /// Returns an error if the Store cannot be opened.
    pub async fn open_local(data_dir: &std::path::Path) -> Result<Self, RuntimeError> {
        Self::open_with_providers(data_dir, Vec::new(), Vec::new()).await
    }

    /// Opens local data with caller-supplied routes and provider adapters, without starting tools or MCP.
    /// Call [`Self::pin_project_roots`] before accepting work on saved projects.
    ///
    /// # Errors
    /// Returns an error if the data cannot be opened or registrations are invalid.
    pub async fn open_with_providers(
        data_dir: &std::path::Path,
        routes: Vec<Route>,
        providers: Vec<ProviderRegistration>,
    ) -> Result<Self, RuntimeError> {
        Self::open_with_tools(data_dir, routes, providers, Vec::new(), None).await
    }

    /// Opens local data with host-registered tools behind Runtime's dispatch broker.
    /// Call [`Self::pin_project_roots`] before accepting work on saved projects.
    ///
    /// # Errors
    /// Returns an error if the data cannot be opened or registrations are invalid.
    pub async fn open_with_tools(
        data_dir: &std::path::Path,
        routes: Vec<Route>,
        providers: Vec<ProviderRegistration>,
        tools: Vec<ToolRegistration>,
        shell_environment: impl Into<crate::ShellEnvironmentState>,
    ) -> Result<Self, RuntimeError> {
        let shell_environment = shell_environment.into();
        let data_dir = data_dir.to_path_buf();
        tokio::task::spawn_blocking(move || {
            let store =
                Store::open(data_dir.join("hull.sqlite")).map_err(RuntimeError::from_store)?;
            Self::new_with_tools(
                store,
                data_dir.join("artifacts"),
                Some(data_dir),
                routes,
                providers,
                tools,
                shell_environment,
            )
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
    #[cfg(test)]
    pub(crate) fn new(
        store: Store,
        artifact_root: impl Into<PathBuf>,
        routes: Vec<Route>,
        providers: Vec<ProviderRegistration>,
    ) -> Result<Self, RuntimeError> {
        Self::new_with_tools(
            store,
            artifact_root,
            None,
            routes,
            providers,
            Vec::new(),
            None,
        )
    }

    /// Constructs a Runtime with immutable host-registered tools behind its sole dispatch broker.
    ///
    /// Call [`Self::pin_project_roots`] before accepting work on existing projects. Async host
    /// constructors perform this startup step, leaving slow folders to finish in the background.
    ///
    /// Tool implementations receive only a scoped invocation and cancellation token. The Runtime
    /// commits effect intent and dispatch admission before invoking them. When the captured shell
    /// environment is absent, child processes cannot start; unrelated tools remain available.
    ///
    /// # Errors
    ///
    /// Returns an error when routes, providers, or tool registrations contain duplicate or invalid
    /// identities, or when a registered tool schema uses constraints Runtime cannot enforce.
    pub(crate) fn new_with_tools(
        store: Store,
        artifact_root: impl Into<PathBuf>,
        data_dir: Option<PathBuf>,
        routes: Vec<Route>,
        providers: Vec<ProviderRegistration>,
        tools: Vec<ToolRegistration>,
        shell_environment: impl Into<ShellEnvironmentState>,
    ) -> Result<Self, RuntimeError> {
        Self::build_with_sessions(
            store,
            artifact_root,
            data_dir,
            routes,
            providers,
            tools,
            Vec::new(),
            None,
            shell_environment.into(),
        )
    }

    /// Opens local data and connects project-scoped MCP servers behind the Runtime's
    /// existing durable effect broker. Session handles remain private to Runtime.
    /// Stdio servers require the captured shell environment; HTTP servers do not.
    ///
    /// # Errors
    /// Returns an error if Runtime construction fails. A server that cannot connect or discover
    /// tools is skipped and reported by [`Runtime::project_mcp_failures`]; it does not alone fail
    /// construction or disable healthy servers.
    pub async fn open_with_mcp_servers(
        data_dir: &std::path::Path,
        routes: Vec<Route>,
        providers: Vec<ProviderRegistration>,
        tools: Vec<ToolRegistration>,
        servers: Vec<McpServerRegistration>,
        shell_environment: impl Into<ShellEnvironmentState>,
    ) -> Result<Self, RuntimeError> {
        let store_path = data_dir.join("hull.sqlite");
        let store = tokio::task::spawn_blocking(move || Store::open(store_path))
            .await
            .map_err(RuntimeError::StoreWorkerFailedCause)?
            .map_err(RuntimeError::from_store)?;
        Self::new_with_mcp_servers_and_hooks(
            store,
            data_dir.join("artifacts"),
            Some(data_dir.to_path_buf()),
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
        data_dir: Option<PathBuf>,
        routes: Vec<Route>,
        providers: Vec<ProviderRegistration>,
        mut tools: Vec<ToolRegistration>,
        servers: Vec<McpServerRegistration>,
        hook_config_paths: Option<hooks::HookConfigPaths>,
        shell_environment: impl Into<ShellEnvironmentState>,
    ) -> Result<Self, RuntimeError> {
        let shell_environment = shell_environment.into();
        // A host Runtime launches no local process until a run lists tools or a server is
        // tested; `start_host_mcp` connects the registry then.
        // `start_host_mcp` rereads the host registry, so only a Runtime with a data folder defers.
        let defer_local = data_dir.is_some() && hook_config_paths.is_some();
        let idle_host_keys: HashSet<_> = servers
            .iter()
            .filter(|server| {
                server.key.project().is_none()
                    && matches!(&server.transport, crate::McpTransportConfig::Stdio(_))
            })
            .map(|server| server.key.clone())
            .collect();
        let (local, servers): (Vec<_>, Vec<_>) = servers.into_iter().partition(|server| {
            defer_local
                && server.key.project().is_none()
                && matches!(server.transport, crate::McpTransportConfig::Stdio(_))
        });
        let start_pending = !local.is_empty();
        let initial_shell_environment = shell_environment.current();
        let (connected, failures) = connect_mcp_servers(
            servers,
            initial_shell_environment.as_ref(),
            hook_config_paths
                .as_ref()
                .map(|paths| crate::host_mcp_lifecycle::auth_directory(&paths.user_data_dir))
                .as_deref(),
            tokio_util::sync::CancellationToken::new(),
        )
        .await;
        let mut failures: HashMap<Option<super::ProjectId>, Vec<super::McpServerFailure>> =
            failures
                .into_iter()
                .fold(HashMap::new(), |mut failures, (project, failure)| {
                    failures.entry(project).or_default().push(failure);
                    failures
                });
        let mut sessions = Vec::with_capacity(connected.len());
        let mut host_tools = HashMap::new();
        let mut host_sessions = Vec::new();
        for entry in connected {
            let project = entry.session.key().project();
            if project.is_none() {
                let session = entry.session.clone();
                match crate::host_mcp_lifecycle::register_host_mcp_catalog(&mut host_tools, entry) {
                    Ok(()) => host_sessions.push(session),
                    Err(failure) => {
                        close_logged(std::slice::from_ref(&session)).await;
                        failures.entry(None).or_default().push(failure);
                    }
                }
            } else {
                for schema in entry.catalog.tools {
                    let registration = ToolRegistration::mcp(
                        project,
                        entry.session.clone(),
                        entry.catalog.revision.clone(),
                        schema,
                    );
                    tools.push(registration);
                }
                sessions.push(entry.session);
            }
        }
        match Self::build_with_sessions(
            store,
            artifact_root,
            data_dir,
            routes,
            providers,
            tools,
            sessions.clone(),
            hook_config_paths,
            shell_environment,
        ) {
            Ok(runtime) => {
                {
                    let mut context = runtime
                        .inner
                        .host_mcp
                        .write()
                        .map_err(|_| RuntimeError::StoreWorkerFailed)?;
                    context.tools = host_tools;
                    context.sessions = host_sessions;
                    context.idle_sessions = context
                        .sessions
                        .iter()
                        .filter(|session| idle_host_keys.contains(session.key()))
                        .cloned()
                        .collect();
                    context.start_pending = start_pending;
                }
                runtime.start_idle_host_mcp_reaper();
                if let Err(error) = runtime.pin_project_roots_at_startup().await {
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
                close_logged(&host_sessions).await;
                Err(error)
            }
        }
    }

    fn build_with_sessions(
        store: Store,
        artifact_root: impl Into<PathBuf>,
        data_dir: Option<PathBuf>,
        routes: Vec<Route>,
        providers: Vec<ProviderRegistration>,
        tools: Vec<ToolRegistration>,
        mcp_sessions: Vec<Arc<McpSession>>,
        hook_config_paths: Option<hooks::HookConfigPaths>,
        shell_environment: ShellEnvironmentState,
    ) -> Result<Self, RuntimeError> {
        let artifact_root = artifact_root.into();
        let mut tools = tools;
        let hull_seat = store.hull_seat_id();
        let store = Arc::new(Mutex::new(Some(store)));
        let store_workers = tokio_util::task::TaskTracker::new();
        // A closed tracker still accepts new tasks; wait() then acts as an idle barrier.
        store_workers.close();
        let (changes, _) = broadcast::channel(super::PROVISIONAL_CAPACITY);
        tools.push(ask_user::tool_registration()?);
        tools.push(ask_user::withdraw::tool_registration()?);
        tools.push(todo::tool_registration()?);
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
                    "list_projects"
                        | "add_project"
                        | "search_chat_history"
                        | "answer_decision"
                        | "correct_profile"
                        | "github_skill_install"
                        | "mcp_servers"
                )
                || matches!(
                    name.as_str(),
                    "project.list_dir"
                        | "project.create_pod"
                        | "project.rename"
                        | "project.rename_seat"
                        | "project.seat_role_prompt"
                        | "project.start_seat_fresh"
                        | "project.remove_seat"
                        | "project.remove_team_object"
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
        Ok(Self {
            inner: Arc::new(RuntimeInner {
                hull_seat,
                store,
                artifact_root: artifact_root.clone(),
                data_dir,
                shell_environment,
                hook_config_paths,
                hook_config_cache: Arc::default(),
                session_starts: Mutex::default(),
                host_project: Mutex::new(None),
                route_registry: RwLock::new(super::RouteRegistry {
                    catalog_identities: HashMap::new(),
                    routes: route_map,
                    providers: provider_map,
                    host_settings: None,
                    seat_preference: Default::default(),
                    auto_compact_percent: super::DEFAULT_AUTO_COMPACT_PERCENT,
                }),
                provider_config_writes: Mutex::new(()),
                user_profile_rewrite_gate: AsyncMutex::new(None),
                skill_config_lock: Arc::new(Mutex::new(())),
                discovered_github_skills: RwLock::new(HashMap::new()),
                provider_rate_limits: Mutex::new(HashMap::new()),
                context_usage: Mutex::new(HashMap::new()),
                compactions: Mutex::new(HashMap::new()),
                displayed_todo_revisions: Mutex::new(HashMap::new()),
                code_outputs: Mutex::default(),
                tools: tool_map,
                host_mcp: RwLock::new(crate::HostMcpContext {
                    tools: HashMap::new(),
                    sessions: Vec::new(),
                    idle_sessions: Vec::new(),
                    retired: Vec::new(),
                    start_pending: false,
                    connecting: HashMap::new(),
                    listed: HashMap::new(),
                    last_used: tokio::time::Instant::now(),
                    reaper_running: false,
                }),
                host_mcp_mutation_gate: tokio::sync::Semaphore::new(1),
                project_host_contexts: RwLock::new(HashMap::new()),
                mcp_failures: RwLock::new(HashMap::new()),
                project_context_registration_gates: AsyncMutex::new(HashMap::new()),
                project_mutation_lock: Arc::new(Mutex::new(())),
                project_roots: Mutex::new(HashMap::new()),
                project_team_definition_issues: Mutex::new(HashMap::new()),
                project_file_reads: Mutex::new(project_edit::ReadLedger::default()),
                file_claims: Mutex::default(),
                mcp_sessions,
                store_workers,
                pending_summaries: Mutex::default(),
                active: Mutex::new(HashMap::new()),
                side_replies: Mutex::default(),
                queued_seat_messages: Mutex::new(HashMap::new()),
                seat_deliveries: Mutex::new(HashMap::new()),
                seat_submission_gate: tokio::sync::Mutex::new(()),
                changes,
                tool_activity: Arc::new(super::tool_activity::ToolActivityRegistry::default()),
                network_path: std::sync::OnceLock::new(),
                run_registered: tokio::sync::Notify::new(),
                routine_scheduler_changed: Arc::default(),
                routine_scheduler_task: Mutex::new(None),
                routine_scheduler_contexts: Mutex::new(None),
                shutdown: tokio_util::sync::CancellationToken::new(),
                shutting_down: Mutex::new(None),
                operations: tokio_util::task::TaskTracker::new(),
                shell_tasks: Arc::new(shell::ShellTasks::default()),
                resized_images: Arc::default(),
            }),
        })
    }
}
