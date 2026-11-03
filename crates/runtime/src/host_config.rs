//! Host-owned provider route configuration loaded from the private Runtime data directory.

mod missing_oauth_profile;
mod runtime_open;
pub use runtime_open::{open_host_runtime, open_project_free_host_runtime};

use hull_core::{ContentHash, ProjectId, ProjectRelativePath, SourceRevision};
use hull_providers::{
    Capability, CredentialRef, ProviderEffort, ProviderId, Route, RouteCapabilities, RouteId,
    adapters::{
        AnthropicAdapter, AnthropicOAuthError, AnthropicOAuthSessionManager, AuthError,
        CredentialSource, EnvCredentialSource, OpenAiAdapter, OpenAiSiwcError,
        OpenAiSiwcSessionManager, Secret,
    },
};
use serde::Deserialize;
use std::{
    collections::{HashMap, HashSet},
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};
use thiserror::Error;
use tokio::sync::Mutex as AsyncMutex;
use url::Url;

use crate::auth::{self, AuthProvider};
pub use crate::project_mcp_config::HostMcpConfigError;
use crate::project_mcp_config::load_project_mcp_servers;
use crate::{ProviderRegistration, Runtime, RuntimeError, ToolRegistration};

const CONFIG_FILE: &str = "provider-routes.json";
const MAX_CONFIG_BYTES: usize = 1_048_576;
const CONFIG_SOURCE: &str = "hull-cli/provider-routes.json";
const DEFAULT_CONNECT_TIMEOUT_SECONDS: u64 = 10;
const DEFAULT_STREAM_IDLE_TIMEOUT_SECONDS: u64 = 600;
struct UnavailableCredentials;

impl CredentialSource for UnavailableCredentials {
    fn resolve(&self, _reference: &CredentialRef) -> Result<Secret, AuthError> {
        Err(AuthError::unavailable())
    }
}

static TEMP_CONFIG_ID: AtomicU64 = AtomicU64::new(0);
const DEFAULT_OAUTH_ROUTES: &str = r#"{
  "default_route": "openai_siwc",
  "routes": [
    {
      "id": "openai_siwc",
      "provider_id": "openai-siwc",
      "provider": "openai",
      "endpoint": "https://api.openai.com/v1",
      "model": "gpt-6-luna",
      "auth": "openai_siwc",
      "effort": "low",
      "max_output_tokens": 256,
      "connect_timeout_seconds": 10,
      "stream_idle_timeout_seconds": 600
    },
    {
      "id": "anthropic_subscription_oauth",
      "provider_id": "anthropic-subscription",
      "provider": "anthropic",
      "endpoint": "https://api.anthropic.com",
      "model": "claude-haiku-5-5",
      "auth": "anthropic_subscription_oauth",
      "effort": "low",
      "max_output_tokens": 256,
      "connect_timeout_seconds": 10,
      "stream_idle_timeout_seconds": 600
    }
  ]
}"#;

/// Configured host provider routes, adapters, and their default selection.
///
/// Credential values are never stored in this configuration. The adapters resolve their
/// provider-specific API key from the corresponding environment-backed source when a request is
/// made.
pub struct HostProviderRoutes {
    pub routes: Vec<Route>,
    pub providers: Vec<ProviderRegistration>,
    pub default_route: Option<RouteId>,
    pub route_source: Option<SourceRevision>,
    pub request_defaults: Vec<(RouteId, ProviderRequestDefaults)>,
    pub route_summaries: Vec<ConfiguredRouteSummary>,
}

/// Immutable host-side route selection data retained alongside the loaded Runtime.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct HostProviderRouteSettings {
    pub default_route: Option<RouteId>,
    pub route_source: Option<SourceRevision>,
    pub request_defaults: Vec<(RouteId, ProviderRequestDefaults)>,
    pub configured_routes: Vec<RouteId>,
    pub route_summaries: Vec<ConfiguredRouteSummary>,
}

/// Non-secret route details for user-facing model and setup status.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ConfiguredRouteSummary {
    pub id: RouteId,
    pub provider_id: String,
    pub model: String,
    pub provider_name: &'static str,
    pub oauth_provider: Option<AuthProvider>,
    pub has_credential_metadata: bool,
}

/// A Store-backed Runtime opened with the host's configured provider routes.
pub struct OpenHostRuntime {
    pub runtime: Runtime,
    pub route_settings: HostProviderRouteSettings,
}

/// Safe failure categories for opening the app-compatible Store and provider Runtime.
#[derive(Debug, Error)]
pub enum OpenHostRuntimeError {
    #[error("could not open the Hull Store")]
    Store(#[source] hull_store::StoreError),
    #[error("provider route configuration could not be loaded")]
    ProviderConfig(#[source] HostProviderConfigError),
    #[error("project MCP configuration could not be loaded")]
    McpConfig(#[source] HostMcpConfigError),
    #[error("project root is unavailable")]
    ProjectRoot(#[source] std::io::Error),
    #[error("could not start the Hull Runtime")]
    Runtime(#[source] RuntimeError),
}

pub(crate) struct ProjectContextRegistrationGate {
    lock: AsyncMutex<()>,
    #[cfg(test)]
    contention_observed: std::sync::atomic::AtomicBool,
}

impl ProjectContextRegistrationGate {
    fn new() -> Self {
        Self {
            lock: AsyncMutex::new(()),
            #[cfg(test)]
            contention_observed: std::sync::atomic::AtomicBool::new(false),
        }
    }

    #[cfg(test)]
    async fn lock_and_observe_contention(&self) -> tokio::sync::MutexGuard<'_, ()> {
        let mut lock = Box::pin(self.lock.lock());
        let mut observed_contention = false;
        std::future::poll_fn(
            |context| match std::future::Future::poll(lock.as_mut(), context) {
                std::task::Poll::Ready(guard) => std::task::Poll::Ready(guard),
                std::task::Poll::Pending => {
                    if !observed_contention {
                        self.contention_observed.store(true, Ordering::Release);
                        observed_contention = true;
                    }
                    std::task::Poll::Pending
                }
            },
        )
        .await
    }
}

impl Runtime {
    fn set_host_project(&self, project: ProjectId) -> Result<(), RuntimeError> {
        let mut host_project = self
            .inner
            .host_project
            .lock()
            .map_err(|_| RuntimeError::StoreWorkerFailed)?;
        *host_project = Some(project);
        Ok(())
    }

    /// Installs project-bound host tools and hooks after verifying the project's canonical Store
    /// root. Re-registering the same project and root is harmless; a changed root is rejected.
    ///
    /// # Errors
    /// Returns an error when the project has no trusted root, its configuration is invalid, or
    /// its context cannot be installed without colliding with an existing registration.
    pub async fn register_host_project_context(
        &self,
        data_dir: &Path,
        project: ProjectId,
    ) -> Result<(), OpenHostRuntimeError> {
        self.register_host_project_context_inner(data_dir, project, None)
            .await
    }

    /// Installs project-bound tools using `fallback_project_root` only when Store has no root.
    /// The fallback is not persisted, matching the legacy host opener's rootless-project behavior.
    ///
    /// # Errors
    /// Returns an error when neither Store nor the fallback provides a usable root, configuration
    /// is invalid, or the context cannot be installed without colliding with another registration.
    pub async fn register_host_project_context_with_fallback(
        &self,
        data_dir: &Path,
        project: ProjectId,
        fallback_project_root: &Path,
    ) -> Result<(), OpenHostRuntimeError> {
        self.register_host_project_context_inner(data_dir, project, Some(fallback_project_root))
            .await
    }

    async fn register_host_project_context_inner(
        &self,
        data_dir: &Path,
        project: ProjectId,
        fallback_project_root: Option<&Path>,
    ) -> Result<(), OpenHostRuntimeError> {
        let _operation = self
            .begin_public_operation()
            .map_err(OpenHostRuntimeError::Runtime)?;
        let registration_gate = self.project_context_registration_gate(project).await;
        #[cfg(test)]
        let _registration = registration_gate.lock_and_observe_contention().await;
        #[cfg(not(test))]
        let _registration = registration_gate.lock.lock().await;
        let root = self
            .canonical_project_root(project, fallback_project_root)
            .await?;
        let existing_root = self
            .inner
            .project_host_contexts
            .read()
            .map_err(|_| OpenHostRuntimeError::Runtime(RuntimeError::InvalidToolRegistration))?
            .get(&project)
            .map(|existing| existing.root.clone());
        if let Some(existing_root) = existing_root {
            if existing_root == root {
                return Ok(());
            }
            return Err(OpenHostRuntimeError::ProjectRoot(std::io::Error::other(
                "project host context is already bound to another root",
            )));
        }

        let mut tools = self.project_tools(project, &root, data_dir)?;

        let sessions = self
            .add_project_mcp_tools(project, &root, &mut tools)
            .await?;

        let context = super::ProjectHostContext {
            root: root.clone(),
            tools,
            hooks: crate::hooks::HookConfigPaths {
                user_data_dir: data_dir.to_path_buf(),
                project_root: root,
            },
            mcp_sessions: sessions.clone(),
        };
        self.install_project_context(project, context, &sessions)
            .await
    }

    async fn project_context_registration_gate(
        &self,
        project: ProjectId,
    ) -> Arc<ProjectContextRegistrationGate> {
        let mut gates = self.inner.project_context_registration_gates.lock().await;
        gates.retain(|_, gate| gate.strong_count() > 0);
        if let Some(gate) = gates.get(&project).and_then(std::sync::Weak::upgrade) {
            return gate;
        }
        let gate = Arc::new(ProjectContextRegistrationGate::new());
        gates.insert(project, Arc::downgrade(&gate));
        gate
    }

    async fn canonical_project_root(
        &self,
        project: ProjectId,
        fallback_project_root: Option<&Path>,
    ) -> Result<PathBuf, OpenHostRuntimeError> {
        let roster = self
            .project_roster(project, 1)
            .await
            .map_err(|error| match error {
                RuntimeError::Store(error) => OpenHostRuntimeError::Store(error),
                error => OpenHostRuntimeError::Runtime(error),
            })?;
        let stored_root = roster
            .project
            .root
            .or_else(|| fallback_project_root.map(Path::to_path_buf))
            .ok_or_else(|| {
                OpenHostRuntimeError::ProjectRoot(std::io::Error::other(
                    "project has no trusted root",
                ))
            })?;
        self.blocking_call(move || {
            let root = fs::canonicalize(stored_root).and_then(|root| {
                if root.is_dir() {
                    Ok(root)
                } else {
                    Err(std::io::Error::other("not a directory"))
                }
            });
            Ok(root)
        })
        .await
        .map_err(OpenHostRuntimeError::Runtime)?
        .map_err(OpenHostRuntimeError::ProjectRoot)
    }

    fn project_tools(
        &self,
        project: ProjectId,
        root: &Path,
        data_dir: &Path,
    ) -> Result<HashMap<String, ToolRegistration>, OpenHostRuntimeError> {
        let mut tools = HashMap::new();
        for registration in host_tool_registrations(project, root, data_dir) {
            if registration.project_scope() != Some(project) {
                continue;
            }
            let schema = registration.schema();
            let name = schema.name.clone();
            let bytes = serde_json::to_vec(&schema.schema).map_err(|_| {
                OpenHostRuntimeError::Runtime(RuntimeError::InvalidToolRegistration)
            })?;
            if name.trim().is_empty()
                || schema.version == 0
                || schema.schema_hash != ContentHash::sha256(&bytes)
                || !schema.schema.is_object()
                || !super::tool_schema::supported_host_tool_schema(&schema.schema)
                || tools.insert(name, registration).is_some()
            {
                return Err(OpenHostRuntimeError::Runtime(
                    RuntimeError::InvalidToolRegistration,
                ));
            }
        }
        if tools
            .keys()
            .any(|name| self.inner.tools.contains_key(&(None, name.clone())))
        {
            return Err(OpenHostRuntimeError::Runtime(
                RuntimeError::InvalidToolRegistration,
            ));
        }
        Ok(tools)
    }

    async fn install_project_context(
        &self,
        project: ProjectId,
        context: super::ProjectHostContext,
        sessions: &[std::sync::Arc<crate::McpSession>],
    ) -> Result<(), OpenHostRuntimeError> {
        let context_root = context.root.clone();
        let existing_root = {
            let mut contexts = self.inner.project_host_contexts.write().map_err(|_| {
                OpenHostRuntimeError::Runtime(RuntimeError::InvalidToolRegistration)
            })?;
            if let Some(existing) = contexts.get(&project) {
                Some(existing.root.clone())
            } else {
                contexts.insert(project, context);
                None
            }
        };
        if let Some(existing_root) = existing_root {
            let same_root = existing_root == context_root;
            let _ = crate::close_mcp_sessions(sessions).await;
            if same_root {
                return Ok(());
            }
            return Err(OpenHostRuntimeError::ProjectRoot(std::io::Error::other(
                "project host context is already bound to another root",
            )));
        }
        Ok(())
    }

    async fn add_project_mcp_tools(
        &self,
        project: ProjectId,
        root: &Path,
        tools: &mut HashMap<String, ToolRegistration>,
    ) -> Result<Vec<std::sync::Arc<crate::McpSession>>, OpenHostRuntimeError> {
        let project_root = root.to_path_buf();
        let servers = self
            .blocking_call(move || Ok(load_project_mcp_servers(project, &project_root)))
            .await
            .map_err(OpenHostRuntimeError::Runtime)?
            .map_err(OpenHostRuntimeError::McpConfig)?;
        let mut sessions = Vec::with_capacity(servers.len());
        let mut session_keys = HashSet::new();
        for registration in servers {
            if !session_keys.insert(registration.key.clone()) {
                let _ = crate::close_mcp_sessions(&sessions).await;
                return Err(OpenHostRuntimeError::Runtime(RuntimeError::McpSetup));
            }
            let key = registration.key;
            let connection = match registration.transport {
                crate::McpTransportConfig::Stdio(server) => {
                    crate::McpSession::connect_stdio(
                        key,
                        server,
                        tokio_util::sync::CancellationToken::new(),
                    )
                    .await
                }
                crate::McpTransportConfig::StreamableHttp {
                    endpoint,
                    bearer_token,
                } => {
                    crate::McpSession::connect_http(
                        key,
                        endpoint,
                        bearer_token,
                        tokio_util::sync::CancellationToken::new(),
                    )
                    .await
                }
            };
            let session = if let Ok(session) = connection {
                std::sync::Arc::new(session)
            } else {
                let _ = crate::close_mcp_sessions(&sessions).await;
                return Err(OpenHostRuntimeError::Runtime(RuntimeError::McpSetup));
            };
            let Ok(schemas) = session.discover_tools().await else {
                let _ = session.close().await;
                let _ = crate::close_mcp_sessions(&sessions).await;
                return Err(OpenHostRuntimeError::Runtime(RuntimeError::McpSetup));
            };
            let Ok(catalog_bytes) = serde_json::to_vec(&schemas) else {
                let _ = session.close().await;
                let _ = crate::close_mcp_sessions(&sessions).await;
                return Err(OpenHostRuntimeError::Runtime(
                    RuntimeError::InvalidToolRegistration,
                ));
            };
            let revision = ContentHash::sha256(&catalog_bytes);
            for schema in schemas {
                let registration =
                    ToolRegistration::mcp(project, session.clone(), revision.clone(), schema);
                let name = registration.schema().name.clone();
                if self.inner.tools.contains_key(&(None, name.clone())) || tools.contains_key(&name)
                {
                    let _ = session.close().await;
                    let _ = crate::close_mcp_sessions(&sessions).await;
                    return Err(OpenHostRuntimeError::Runtime(
                        RuntimeError::InvalidToolRegistration,
                    ));
                }
                tools.insert(name, registration);
            }
            sessions.push(session);
        }
        Ok(sessions)
    }
}

/// Builds the host-authorized tool set shared by app and CLI Runtime instances.
///
/// Project tools are bound to the supplied project root. `data_dir` remains in the signature for
/// host API compatibility.
#[must_use]
pub fn host_tool_registrations(
    project: ProjectId,
    project_root: &Path,
    data_dir: &Path,
) -> Vec<ToolRegistration> {
    host_tool_registrations_with_user_root(
        project,
        project_root,
        data_dir,
        std::env::var_os("HOME").map(PathBuf::from),
    )
}

fn host_tool_registrations_with_user_root(
    project: ProjectId,
    project_root: &Path,
    data_dir: &Path,
    user_root: Option<PathBuf>,
) -> Vec<ToolRegistration> {
    let mut tools = vec![
        ToolRegistration::project_shell(),
        ToolRegistration::project_file_read(project, project_root),
        ToolRegistration::project_file_write(project, project_root),
        ToolRegistration::project_set_working_directory(project, project_root),
        crate::web_search::registration(data_dir),
        ToolRegistration::project_edit(project, project_root),
        ToolRegistration::project_grep(project, project_root),
        ToolRegistration::project_glob(project, project_root),
        ToolRegistration::project_list_dir(project, project_root),
        ToolRegistration::project_apply_patch(project, project_root),
    ];
    tools.push(ToolRegistration::skill_for_project(
        project,
        project_root,
        user_root,
    ));
    tools.push(crate::web_fetch::registration());
    tools.push(ToolRegistration::project_create_pod(project));
    tools.push(ToolRegistration::project_rename_pod(project));
    tools.push(ToolRegistration::project_set_seat_pod(project));
    tools.push(ToolRegistration::project_delegate_work(project));
    tools.push(ToolRegistration::project_handoff_work(project));
    tools.push(ToolRegistration::project_complete_work(project));
    tools.push(ToolRegistration::project_list_seats(project));
    tools.push(ToolRegistration::project_list_missions(project));
    tools.push(ToolRegistration::project_create_mission(project));
    tools.push(ToolRegistration::project_create_slice(project));
    tools.push(ToolRegistration::project_read_seat_plan(project));
    tools.push(ToolRegistration::project_create_routine(project));
    tools.push(ToolRegistration::project_create_own_routine(project));
    tools.push(ToolRegistration::project_list_own_routines(project));
    tools.push(ToolRegistration::project_cancel_own_routine(project));
    tools.push(ToolRegistration::project_update_lead_seat_instructions(
        project,
        project_root,
    ));
    tools
}

/// Optional generation defaults for one configured provider route.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ProviderRequestDefaults {
    pub effort: Option<ProviderEffort>,
    pub max_output_tokens: Option<u32>,
}

/// A safe configuration-loading error that does not include config values or credentials.
#[derive(Debug, Error)]
pub enum HostProviderConfigError {
    #[error("could not read provider route configuration")]
    Read(#[source] std::io::Error),
    #[error("provider route configuration is invalid")]
    Invalid,
    #[error("provider route configuration is invalid")]
    InvalidJson(#[source] serde_json::Error),
    #[error("provider route configuration is invalid")]
    AuthMetadata(#[source] auth::AuthError),
    #[error("provider route configuration is invalid")]
    OpenAiSession(#[source] OpenAiSiwcError),
    #[error("provider route configuration is invalid")]
    AnthropicSession(#[source] AnthropicOAuthError),
    #[error("provider route configuration could not be fingerprinted")]
    Fingerprint,
    #[error("provider route configuration could not be refreshed in Runtime")]
    Runtime(#[source] RuntimeError),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RouteFile {
    default_route: String,
    routes: Vec<RouteEntry>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RouteEntry {
    id: String,
    provider_id: String,
    provider: ProviderKind,
    endpoint: String,
    model: String,
    #[serde(default)]
    auth: Option<RouteAuth>,
    effort: Option<ProviderEffort>,
    max_output_tokens: Option<u32>,
    #[serde(default = "default_connect_timeout_seconds")]
    connect_timeout_seconds: u64,
    #[serde(default = "default_stream_idle_timeout_seconds")]
    stream_idle_timeout_seconds: Option<u64>,
}

fn default_connect_timeout_seconds() -> u64 {
    DEFAULT_CONNECT_TIMEOUT_SECONDS
}

fn configured_connect_timeout(seconds: u64) -> Result<Duration, HostProviderConfigError> {
    if seconds == 0 {
        return Err(HostProviderConfigError::Invalid);
    }
    let timeout = Duration::from_secs(seconds);
    if Instant::now().checked_add(timeout).is_none() {
        return Err(HostProviderConfigError::Invalid);
    }
    Ok(timeout)
}

#[allow(
    clippy::unnecessary_wraps,
    reason = "Serde uses Option to preserve explicit null while this default covers only an omitted field."
)]
fn default_stream_idle_timeout_seconds() -> Option<u64> {
    Some(DEFAULT_STREAM_IDLE_TIMEOUT_SECONDS)
}

fn configured_stream_idle_timeout(
    seconds: Option<u64>,
) -> Result<Option<Duration>, HostProviderConfigError> {
    let Some(seconds) = seconds else {
        return Ok(None);
    };
    if seconds == 0 {
        return Err(HostProviderConfigError::Invalid);
    }
    let timeout = Duration::from_secs(seconds);
    if Instant::now().checked_add(timeout).is_none() {
        return Err(HostProviderConfigError::Invalid);
    }
    Ok(Some(timeout))
}

#[derive(Clone, Copy, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
enum RouteAuth {
    ApiKey,
    OpenaiSiwc,
    AnthropicSubscriptionOauth,
}

/// Configured route profiles eligible for Hull-managed OAuth login.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OAuthRouteProfile {
    pub provider: AuthProvider,
    pub route_id: String,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
enum ProviderKind {
    Openai,
    Anthropic,
    Openrouter,
}

impl ProviderKind {
    const fn display_name(self) -> &'static str {
        match self {
            Self::Openai => "OpenAI",
            Self::Anthropic => "Anthropic",
            Self::Openrouter => "OpenRouter",
        }
    }
}

/// Loads provider routes from `provider-routes.json` in `data_dir`.
///
/// The file format is `{"default_route":"route-id","routes":[{"id":"route-id",
/// "provider_id":"openai-primary","provider":"openai","endpoint":
/// "https://api.openai.com/v1","model":"model-name","auth":"api_key"}]}`. The optional
/// `auth` is `api_key` (the legacy default), `openai_siwc`, or
/// `anthropic_subscription_oauth`. The `openrouter` provider supports only `api_key`, uses the
/// `OpenRouter` Responses API endpoint, and reads its key only from `OPENROUTER_API_KEY`. Model IDs
/// may use `OpenRouter`'s namespaced form such as `nvidia/model-name:free`. OAuth modes are
/// provider-specific and require a Hull-managed Keychain profile bound to the route. API keys
/// remain in the provider's credential source, not in this file. A missing
/// `connect_timeout_seconds` defaults to 10 seconds and must be positive. The
/// `stream_idle_timeout_seconds` field defaults to 600 seconds. Set it to `null` to disable only
/// the stream read-idle timeout for that route. Explicit cancellation remains active. These are
/// Hull policy defaults, not provider guarantees about maximum thinking time. A missing file means
/// routes are not yet configured.
///
/// # Errors
/// Returns an error for unreadable or invalid configuration. Error text intentionally omits
/// values from the file.
#[allow(
    clippy::too_many_lines,
    reason = "Route validation, provider auth-mode selection, and route/default registration are one atomic configuration load."
)]
pub fn load_host_provider_routes(
    data_dir: &Path,
) -> Result<HostProviderRoutes, HostProviderConfigError> {
    load_host_provider_routes_with_siwc_policy(
        data_dir,
        std::env::var_os("HULL_DISABLE_OPENAI_SIWC_KEYCHAIN").is_none(),
        |lock_root| OpenAiSiwcSessionManager::new_with_lock_root(lock_root.to_path_buf()),
    )
}

#[allow(
    clippy::too_many_lines,
    reason = "Route validation, credential-mode selection, and route registration form one configuration transaction."
)]
fn load_host_provider_routes_with_siwc_policy(
    data_dir: &Path,
    allow_siwc_keychain: bool,
    new_siwc_manager: impl Fn(
        &Path,
    ) -> Result<
        OpenAiSiwcSessionManager,
        hull_providers::adapters::OpenAiSiwcError,
    >,
) -> Result<HostProviderRoutes, HostProviderConfigError> {
    let openrouter_credentials: Arc<dyn CredentialSource> =
        Arc::new(EnvCredentialSource::openrouter());
    load_host_provider_routes_with_sources(
        data_dir,
        allow_siwc_keychain,
        new_siwc_manager,
        &openrouter_credentials,
    )
}

#[allow(
    clippy::too_many_lines,
    reason = "Route validation, adapter selection, and route registration must remain one configuration transaction."
)]
fn load_host_provider_routes_with_sources(
    data_dir: &Path,
    allow_siwc_keychain: bool,
    new_siwc_manager: impl Fn(
        &Path,
    ) -> Result<
        OpenAiSiwcSessionManager,
        hull_providers::adapters::OpenAiSiwcError,
    >,
    openrouter_credentials: &Arc<dyn CredentialSource>,
) -> Result<HostProviderRoutes, HostProviderConfigError> {
    let path = data_dir.join(CONFIG_FILE);
    let contents = match read_route_config(&path) {
        Ok(contents) => contents,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(HostProviderRoutes {
                routes: Vec::new(),
                providers: Vec::new(),
                default_route: None,
                route_source: None,
                request_defaults: Vec::new(),
                route_summaries: Vec::new(),
            });
        }
        Err(error) => return Err(HostProviderConfigError::Read(error)),
    };
    let file: RouteFile =
        serde_json::from_slice(&contents).map_err(HostProviderConfigError::InvalidJson)?;
    if file.routes.is_empty() {
        return Err(HostProviderConfigError::Invalid);
    }

    let mut routes = Vec::with_capacity(file.routes.len());
    let mut providers = Vec::with_capacity(file.routes.len());
    let mut request_defaults = Vec::with_capacity(file.routes.len());
    let mut route_summaries = Vec::with_capacity(file.routes.len());
    let mut route_ids = HashSet::new();
    let mut provider_ids = HashSet::new();
    let mut has_default = false;
    for entry in file.routes {
        if !valid_token(&entry.id)
            || !valid_token(&entry.provider_id)
            || !valid_model_id(entry.provider, &entry.model)
            || !valid_endpoint(&entry.endpoint)
            || !route_ids.insert(entry.id.clone())
            || !provider_ids.insert(entry.provider_id.clone())
        {
            return Err(HostProviderConfigError::Invalid);
        }
        has_default |= entry.id == file.default_route;
        let provider_id = ProviderId::from(entry.provider_id.as_str());
        let route_id = RouteId::from(entry.id.as_str());
        if entry.max_output_tokens == Some(0) {
            return Err(HostProviderConfigError::Invalid);
        }
        let connect_timeout = configured_connect_timeout(entry.connect_timeout_seconds)?;
        let stream_idle_timeout =
            configured_stream_idle_timeout(entry.stream_idle_timeout_seconds)?;
        let auth_mode = entry.auth.unwrap_or(RouteAuth::ApiKey);
        let oauth_provider = match auth_mode {
            RouteAuth::OpenaiSiwc => Some(AuthProvider::OpenAi),
            RouteAuth::AnthropicSubscriptionOauth => Some(AuthProvider::Anthropic),
            RouteAuth::ApiKey => None,
        };
        let (credential_ref, adapter): (Option<CredentialRef>, Arc<dyn hull_providers::Provider>) =
            match (entry.provider, auth_mode) {
                (ProviderKind::Openai, RouteAuth::ApiKey) => (
                    Some(CredentialRef::from(entry.provider_id.as_str())),
                    Arc::new(OpenAiAdapter::new_with_timeouts(
                        provider_id.clone(),
                        entry.endpoint.clone(),
                        Arc::new(EnvCredentialSource::openai()),
                        connect_timeout,
                        stream_idle_timeout,
                    )),
                ),
                (ProviderKind::Anthropic, RouteAuth::ApiKey) => (
                    Some(CredentialRef::from(entry.provider_id.as_str())),
                    Arc::new(AnthropicAdapter::new_with_timeouts(
                        provider_id.clone(),
                        entry.endpoint.clone(),
                        Arc::new(EnvCredentialSource::anthropic()),
                        connect_timeout,
                        stream_idle_timeout,
                    )),
                ),
                (ProviderKind::Openrouter, RouteAuth::ApiKey)
                    if is_openrouter_endpoint(&entry.endpoint) =>
                {
                    (
                        Some(CredentialRef::from(entry.provider_id.as_str())),
                        Arc::new(OpenAiAdapter::new_with_timeouts(
                            provider_id.clone(),
                            entry.endpoint.clone(),
                            Arc::clone(openrouter_credentials),
                            connect_timeout,
                            stream_idle_timeout,
                        )),
                    )
                }
                (ProviderKind::Openai, RouteAuth::OpenaiSiwc)
                    if is_openai_endpoint(&entry.endpoint) =>
                {
                    let credential =
                        auth::route_credential_reference(data_dir, AuthProvider::OpenAi, &entry.id)
                            .map_err(HostProviderConfigError::AuthMetadata)?;
                    let adapter: Arc<dyn hull_providers::Provider> = match credential {
                        Some(_) if allow_siwc_keychain => {
                            let sessions = Arc::new(
                                new_siwc_manager(&data_dir.join("oauth-refresh-locks"))
                                    .map_err(HostProviderConfigError::OpenAiSession)?,
                            );
                            Arc::new(OpenAiAdapter::with_siwc_and_timeouts(
                                provider_id.clone(),
                                sessions,
                                connect_timeout,
                                stream_idle_timeout,
                            ))
                        }
                        _ => Arc::new(OpenAiAdapter::new_with_timeouts(
                            provider_id.clone(),
                            entry.endpoint.clone(),
                            Arc::new(UnavailableCredentials),
                            connect_timeout,
                            stream_idle_timeout,
                        )),
                    };
                    (credential, adapter)
                }
                (ProviderKind::Anthropic, RouteAuth::AnthropicSubscriptionOauth)
                    if is_anthropic_endpoint(&entry.endpoint) =>
                {
                    let credential = auth::route_credential_reference(
                        data_dir,
                        AuthProvider::Anthropic,
                        &entry.id,
                    )
                    .map_err(HostProviderConfigError::AuthMetadata)?;
                    let adapter: Arc<dyn hull_providers::Provider> = match credential {
                        Some(_) => {
                            let sessions = Arc::new(
                                AnthropicOAuthSessionManager::new_with_lock_root(
                                    data_dir.join("oauth-refresh-locks"),
                                )
                                .map_err(HostProviderConfigError::AnthropicSession)?,
                            );
                            Arc::new(AnthropicAdapter::with_subscription_oauth_and_timeouts(
                                provider_id.clone(),
                                sessions,
                                connect_timeout,
                                stream_idle_timeout,
                            ))
                        }
                        None => Arc::new(AnthropicAdapter::new_with_timeouts(
                            provider_id.clone(),
                            entry.endpoint.clone(),
                            Arc::new(UnavailableCredentials),
                            connect_timeout,
                            stream_idle_timeout,
                        )),
                    };
                    (credential, adapter)
                }
                _ => return Err(HostProviderConfigError::Invalid),
            };
        let has_credential_metadata = credential_ref.is_some();
        let route = Route::new(
            route_id.clone(),
            provider_id.clone(),
            entry.endpoint.clone(),
            entry.model.clone(),
            credential_ref,
            RouteCapabilities {
                required: [Capability::Streaming].into_iter().collect(),
                available: [Capability::Streaming, Capability::ToolCalls]
                    .into_iter()
                    .collect(),
            },
        );
        // Only validated local metadata establishes this condition. Generic provider failures
        // and expired access-token timestamps must not be reclassified as missing sign-in.
        let adapter = if oauth_provider.is_some() && !has_credential_metadata {
            Arc::new(missing_oauth_profile::MissingOAuthProfile::new(
                route.clone(),
                adapter,
            )) as Arc<dyn hull_providers::Provider>
        } else {
            adapter
        };
        route_summaries.push(ConfiguredRouteSummary {
            id: route_id.clone(),
            provider_id: entry.provider_id.clone(),
            model: entry.model.clone(),
            provider_name: entry.provider.display_name(),
            oauth_provider,
            has_credential_metadata,
        });
        providers.push(ProviderRegistration {
            id: provider_id,
            name: entry.provider_id,
            adapter,
        });
        request_defaults.push((
            route_id,
            ProviderRequestDefaults {
                effort: entry.effort,
                max_output_tokens: entry.max_output_tokens,
            },
        ));
        routes.push(route);
    }
    if !has_default {
        return Err(HostProviderConfigError::Invalid);
    }
    let source_path = ProjectRelativePath::new(CONFIG_SOURCE)
        .map_err(|_| HostProviderConfigError::Fingerprint)?;
    let route_source = SourceRevision::new(source_path, ContentHash::sha256(&contents));
    Ok(HostProviderRoutes {
        routes,
        providers,
        default_route: Some(RouteId::from(file.default_route.as_str())),
        route_source: Some(route_source),
        request_defaults,
        route_summaries,
    })
}

/// Lists route profiles explicitly configured for provider-owned OAuth.
///
/// This reads only route metadata and is safe to call before opening the Runtime or Keychain.
///
/// # Errors
/// Returns an error when route configuration is unreadable or invalid.
pub fn configured_oauth_profiles(
    data_dir: &Path,
) -> Result<Vec<OAuthRouteProfile>, HostProviderConfigError> {
    let contents = match read_route_config(&data_dir.join(CONFIG_FILE)) {
        Ok(contents) => contents,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(HostProviderConfigError::Read(error)),
    };
    let file: RouteFile =
        serde_json::from_slice(&contents).map_err(HostProviderConfigError::InvalidJson)?;
    if file.routes.is_empty() {
        return Err(HostProviderConfigError::Invalid);
    }
    let mut profiles = Vec::new();
    let mut route_ids = HashSet::new();
    let mut provider_ids = HashSet::new();
    let mut has_default = false;
    for route in file.routes {
        configured_connect_timeout(route.connect_timeout_seconds)?;
        configured_stream_idle_timeout(route.stream_idle_timeout_seconds)?;
        if !valid_token(&route.id)
            || !valid_token(&route.provider_id)
            || !valid_model_id(route.provider, &route.model)
            || !valid_endpoint(&route.endpoint)
            || !route_ids.insert(route.id.clone())
            || !provider_ids.insert(route.provider_id.clone())
            || route.max_output_tokens == Some(0)
        {
            return Err(HostProviderConfigError::Invalid);
        }
        has_default |= route.id == file.default_route;
        let auth = route.auth.unwrap_or(RouteAuth::ApiKey);
        match (route.provider, auth) {
            (ProviderKind::Openai, RouteAuth::OpenaiSiwc)
                if is_openai_endpoint(&route.endpoint) =>
            {
                profiles.push(OAuthRouteProfile {
                    provider: AuthProvider::OpenAi,
                    route_id: route.id,
                });
            }
            (ProviderKind::Anthropic, RouteAuth::AnthropicSubscriptionOauth) => {
                if !is_anthropic_endpoint(&route.endpoint) {
                    return Err(HostProviderConfigError::Invalid);
                }
                profiles.push(OAuthRouteProfile {
                    provider: AuthProvider::Anthropic,
                    route_id: route.id,
                });
            }
            (
                ProviderKind::Openai | ProviderKind::Anthropic | ProviderKind::Openrouter,
                RouteAuth::ApiKey,
            ) => {
                if matches!(route.provider, ProviderKind::Openrouter)
                    && !is_openrouter_endpoint(&route.endpoint)
                {
                    return Err(HostProviderConfigError::Invalid);
                }
            }
            _ => return Err(HostProviderConfigError::Invalid),
        }
    }
    if !has_default {
        return Err(HostProviderConfigError::Invalid);
    }
    Ok(profiles)
}

fn read_route_config(path: &Path) -> Result<Vec<u8>, std::io::Error> {
    let file = fs::File::open(path)?;
    let mut contents = Vec::new();
    file.take(MAX_CONFIG_BYTES as u64 + 1)
        .read_to_end(&mut contents)?;
    if contents.len() > MAX_CONFIG_BYTES {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "provider route configuration exceeds the size limit",
        ));
    }
    Ok(contents)
}

fn valid_token(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
}

fn valid_model_id(provider: ProviderKind, value: &str) -> bool {
    if !matches!(provider, ProviderKind::Openrouter) {
        return valid_token(value);
    }
    if value.len() > 128 {
        return false;
    }
    let Some((namespace, model)) = value.split_once('/') else {
        return false;
    };
    let (model, variant) = model
        .split_once(':')
        .map_or((model, None), |(model, variant)| (model, Some(variant)));
    valid_token(namespace)
        && valid_token(model)
        && variant.is_none_or(valid_token)
        && !model.contains('/')
        && !model.contains(':')
        && variant.is_none_or(|variant| !variant.contains(['/', ':']))
}

fn is_openrouter_endpoint(value: &str) -> bool {
    let Ok(endpoint) = Url::parse(value) else {
        return false;
    };
    if !endpoint.username().is_empty()
        || endpoint.password().is_some()
        || endpoint.query().is_some()
        || endpoint.fragment().is_some()
    {
        return false;
    }
    let path = endpoint.path().trim_end_matches('/');
    let official = endpoint.scheme() == "https"
        && endpoint.host_str() == Some("openrouter.ai")
        && endpoint.port().is_none()
        && path == "/api/v1";
    if official {
        return true;
    }
    // Unit acceptance uses an isolated loopback HTTP fixture. Production accepts only the
    // OpenRouter HTTPS origin above.
    #[cfg(test)]
    {
        endpoint.scheme() == "http"
            && matches!(endpoint.host_str(), Some("localhost" | "127.0.0.1"))
            && endpoint.port().is_some()
            && path == "/v1"
    }
    #[cfg(not(test))]
    {
        false
    }
}

pub(crate) fn valid_endpoint(value: &str) -> bool {
    let Some((scheme, remainder)) = value.split_once("://") else {
        return false;
    };
    let local_http = scheme == "http"
        && (remainder.starts_with("localhost:") || remainder.starts_with("127.0.0.1:"));
    let secure_http = scheme == "https";
    let authority = remainder.split('/').next().unwrap_or_default();
    (secure_http || local_http)
        && !authority.is_empty()
        && !authority.contains('@')
        && !value.contains(['?', '#'])
        && value.len() <= 2048
        && !value
            .bytes()
            .any(|byte| byte.is_ascii_whitespace() || byte.is_ascii_control())
}

fn is_openai_endpoint(value: &str) -> bool {
    value.trim_end_matches('/') == "https://api.openai.com/v1"
}

fn is_anthropic_endpoint(value: &str) -> bool {
    value.trim_end_matches('/') == "https://api.anthropic.com"
}

/// Returns the standard configuration file path for host route setup and diagnostics.
#[must_use]
pub fn host_provider_routes_path(data_dir: &Path) -> PathBuf {
    data_dir.join(CONFIG_FILE)
}

/// Creates the default OAuth routes for a new Hull data directory without replacing user config.
/// The CLI calls this before `hull auth login`; other commands continue to treat a missing file as
/// an unconfigured runtime.
///
/// # Errors
/// Returns an error if the data directory cannot be created or the default config cannot be
/// written atomically.
pub fn initialize_host_provider_routes(data_dir: &Path) -> Result<(), HostProviderConfigError> {
    let _lock = crate::provider_connection::lock_provider_routes(data_dir)
        .map_err(HostProviderConfigError::Read)?;
    initialize_host_provider_routes_unlocked(data_dir)
}

pub(crate) fn initialize_host_provider_routes_unlocked(
    data_dir: &Path,
) -> Result<(), HostProviderConfigError> {
    fs::create_dir_all(data_dir).map_err(HostProviderConfigError::Read)?;
    let destination = host_provider_routes_path(data_dir);
    if destination.exists() {
        return Ok(());
    }

    let temporary = loop {
        let id = TEMP_CONFIG_ID.fetch_add(1, Ordering::Relaxed);
        let path = data_dir.join(format!(".{CONFIG_FILE}.{}.{id}.tmp", std::process::id()));
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(mut file) => {
                if let Err(error) = file
                    .write_all(DEFAULT_OAUTH_ROUTES.as_bytes())
                    .and_then(|()| file.sync_all())
                {
                    let _ = fs::remove_file(&path);
                    return Err(HostProviderConfigError::Read(error));
                }
                break path;
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(HostProviderConfigError::Read(error)),
        }
    };

    let install = fs::hard_link(&temporary, &destination);
    let cleanup = fs::remove_file(temporary);
    match install {
        Ok(()) => {
            cleanup.map_err(HostProviderConfigError::Read)?;
            let contents =
                read_route_config(&destination).map_err(HostProviderConfigError::Read)?;
            crate::provider_connection::mark_generated_default_state(data_dir, &contents)
                .map_err(HostProviderConfigError::Read)
        }
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            cleanup.map_err(HostProviderConfigError::Read)
        }
        Err(error) => {
            let _ = cleanup;
            Err(HostProviderConfigError::Read(error))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        HostMcpConfigError, HostProviderConfigError, OpenHostRuntimeError, RouteEntry,
        configured_connect_timeout, configured_oauth_profiles, configured_stream_idle_timeout,
        host_provider_routes_path, initialize_host_provider_routes, load_host_provider_routes,
        valid_model_id,
    };
    use hull_core::{CommandId, ProjectId};
    use hull_providers::ProviderEffort;
    use std::{fs, time::Duration};

    #[tokio::test]
    async fn project_context_registration_and_startup_preserve_file_errors() {
        let directory = tempfile::tempdir().unwrap();
        let data_dir = directory.path().join("data");
        let project_root = directory.path().join("project");
        fs::create_dir_all(&data_dir).unwrap();
        fs::create_dir_all(&project_root).unwrap();
        let project = ProjectId::new();
        let runtime = crate::Runtime::new(
            hull_store::Store::open(data_dir.join("hull.sqlite")).unwrap(),
            data_dir.join("artifacts"),
            Vec::new(),
            Vec::new(),
        )
        .unwrap();
        runtime
            .submit(crate::RuntimeCommand::CreateProject {
                command_id: CommandId::new(),
                project,
                name: "Project context registration".into(),
                root: Some(project_root.clone()),
            })
            .await
            .unwrap();

        fs::write(project_root.join(".mcp.json"), b"{").unwrap();
        assert!(matches!(
            runtime
                .register_host_project_context(&data_dir, project)
                .await,
            Err(OpenHostRuntimeError::McpConfig(
                HostMcpConfigError::InvalidJson(_)
            ))
        ));
        assert!(
            !runtime
                .inner
                .project_host_contexts
                .read()
                .unwrap()
                .contains_key(&project)
        );

        runtime.shutdown(crate::ShutdownMode::Drain).await.unwrap();
        assert!(matches!(
            super::open_host_runtime(&data_dir, project, &project_root).await,
            Err(OpenHostRuntimeError::McpConfig(
                HostMcpConfigError::InvalidJson(_)
            ))
        ));

        fs::remove_dir_all(&project_root).unwrap();
        fs::write(&project_root, "not a directory").unwrap();
        let runtime = crate::Runtime::new(
            hull_store::Store::open(data_dir.join("hull.sqlite")).unwrap(),
            data_dir.join("artifacts"),
            Vec::new(),
            Vec::new(),
        )
        .unwrap();
        assert!(matches!(
            runtime
                .register_host_project_context(&data_dir, project)
                .await,
            Err(OpenHostRuntimeError::ProjectRoot(_))
        ));
        runtime.shutdown(crate::ShutdownMode::Drain).await.unwrap();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    #[allow(clippy::too_many_lines)]
    async fn concurrent_project_context_registration_starts_one_mcp_child() {
        let directory = tempfile::tempdir().unwrap();
        let data_dir = directory.path().join("data");
        let project_root = directory.path().join("project");
        fs::create_dir_all(&data_dir).unwrap();
        fs::create_dir_all(&project_root).unwrap();

        let project = ProjectId::new();
        let start_marker = directory.path().join("mcp-started");
        let request_waiting_marker = directory.path().join("mcp-request-waiting");
        let request_release = directory.path().join("mcp-request-release");
        let exit_marker = directory.path().join("mcp-exited");
        let call_log = directory.path().join("mcp-calls");
        let fixture = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../mcp/tests/fixtures/server.py");
        let config = serde_json::json!({
            "mcpServers": {
                "fixture": {
                    "type": "stdio",
                    "command": "python3",
                    "args": [fixture.to_string_lossy(), "stdio"],
                    "env": {
                        "MCP_CALL_LOG": call_log,
                        "MCP_START_MARKER": start_marker,
                        "MCP_EXIT_MARKER": exit_marker,
                        "MCP_REQUEST_WAITING_MARKER": request_waiting_marker,
                        "MCP_REQUEST_RELEASE": request_release,
                    }
                }
            }
        });
        fs::write(
            project_root.join(".mcp.json"),
            serde_json::to_vec(&config).unwrap(),
        )
        .unwrap();

        let runtime = crate::Runtime::new(
            hull_store::Store::open(data_dir.join("hull.sqlite")).unwrap(),
            data_dir.join("artifacts"),
            Vec::new(),
            Vec::new(),
        )
        .unwrap();
        runtime
            .submit(crate::RuntimeCommand::CreateProject {
                command_id: CommandId::new(),
                project,
                name: "Concurrent MCP registration".into(),
                root: Some(project_root),
            })
            .await
            .unwrap();

        let first_runtime = runtime.clone();
        let first_data_dir = data_dir.clone();
        let first = tokio::spawn(async move {
            first_runtime
                .register_host_project_context(&first_data_dir, project)
                .await
        });
        let first_reached_mcp = tokio::time::timeout(Duration::from_secs(5), async {
            while fs::read_to_string(&request_waiting_marker)
                .map(|contents| contents.lines().count())
                .unwrap_or_default()
                < 1
            {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .is_ok();
        if !first_reached_mcp {
            let starts = fs::read_to_string(&start_marker).unwrap_or_default();
            fs::write(&request_release, "continue").unwrap();
            let first_result = tokio::time::timeout(Duration::from_secs(10), first)
                .await
                .ok()
                .and_then(Result::ok);
            runtime.shutdown(crate::ShutdownMode::Drain).await.unwrap();
            panic!(
                "first registration did not reach an MCP request; child starts: {}; result: {:?}",
                starts.lines().count(),
                first_result
            );
        }
        let registration_gate = runtime.project_context_registration_gate(project).await;

        let second_runtime = runtime.clone();
        let second_data_dir = data_dir.clone();
        let second = tokio::spawn(async move {
            second_runtime
                .register_host_project_context(&second_data_dir, project)
                .await
        });
        let second_reached_gate = tokio::time::timeout(Duration::from_secs(5), async {
            while !registration_gate
                .contention_observed
                .load(std::sync::atomic::Ordering::Acquire)
            {
                tokio::task::yield_now().await;
            }
        })
        .await
        .is_ok();
        let starts_while_first_request_is_held = fs::read_to_string(&start_marker)
            .unwrap_or_default()
            .lines()
            .count();

        fs::write(&request_release, "continue").unwrap();
        let first_result = tokio::time::timeout(Duration::from_secs(10), first)
            .await
            .ok()
            .and_then(Result::ok)
            .and_then(Result::ok);
        let second_result = tokio::time::timeout(Duration::from_secs(10), second)
            .await
            .ok()
            .and_then(Result::ok)
            .and_then(Result::ok);
        let installed_context = runtime
            .inner
            .project_host_contexts
            .read()
            .unwrap()
            .contains_key(&project);
        runtime.shutdown(crate::ShutdownMode::Drain).await.unwrap();
        let child_exited = tokio::time::timeout(Duration::from_secs(3), async {
            while !exit_marker.exists() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .is_ok();
        let starts = fs::read_to_string(&start_marker).unwrap_or_default();

        assert!(
            first_reached_mcp,
            "first registration should reach an MCP request"
        );
        assert!(
            second_reached_gate,
            "second registration should queue on the held project gate"
        );
        assert_eq!(
            starts_while_first_request_is_held, 1,
            "only the first MCP child should start while its request is held"
        );
        assert!(first_result.is_some(), "first registration should succeed");
        assert!(second_result.is_some(), "same-root retry should succeed");
        assert!(installed_context, "one project context should be installed");
        assert!(child_exited, "Runtime shutdown should close the MCP child");
        assert_eq!(
            starts.lines().count(),
            1,
            "concurrent registration should not launch a duplicate MCP child"
        );
    }

    #[tokio::test]
    async fn host_runtime_preserves_store_coordinator_errors() {
        let directory = tempfile::tempdir().unwrap();
        let data_dir = directory.path().join("data");
        let project_root = directory.path().join("project");
        fs::create_dir_all(&data_dir).unwrap();
        fs::create_dir_all(&project_root).unwrap();
        let _store = hull_store::Store::open(data_dir.join("hull.sqlite")).unwrap();

        assert!(matches!(
            super::open_host_runtime(&data_dir, ProjectId::new(), &project_root).await,
            Err(OpenHostRuntimeError::Store(
                hull_store::StoreError::CoordinatorAlreadyRunning
            ))
        ));
    }

    #[tokio::test]
    async fn host_runtime_preserves_invalid_route_config_and_releases_store_lock() {
        let directory = tempfile::tempdir().unwrap();
        let data_dir = directory.path().join("data");
        let project_root = directory.path().join("project");
        fs::create_dir_all(&data_dir).unwrap();
        fs::create_dir_all(&project_root).unwrap();
        fs::write(host_provider_routes_path(&data_dir), b"{").unwrap();

        assert!(matches!(
            crate::open_host_runtime(&data_dir, ProjectId::new(), &project_root).await,
            Err(OpenHostRuntimeError::ProviderConfig(
                HostProviderConfigError::InvalidJson(_)
            ))
        ));

        let _store = hull_store::Store::open(data_dir.join("hull.sqlite"))
            .expect("failed startup releases the Store coordinator lock");
    }

    #[tokio::test]
    async fn host_runtime_uses_fallback_root_when_project_has_no_root() {
        let directory = tempfile::tempdir().unwrap();
        let data_dir = directory.path().join("data");
        let project_root = directory.path().join("project");
        fs::create_dir_all(&data_dir).unwrap();
        fs::create_dir_all(&project_root).unwrap();
        let project = ProjectId::new();
        let runtime = crate::Runtime::new(
            hull_store::Store::open(data_dir.join("hull.sqlite")).unwrap(),
            data_dir.join("artifacts"),
            Vec::new(),
            Vec::new(),
        )
        .unwrap();
        runtime
            .submit(crate::RuntimeCommand::CreateProject {
                command_id: CommandId::new(),
                project,
                name: "Fallback root startup".into(),
                root: None,
            })
            .await
            .unwrap();
        runtime.shutdown(crate::ShutdownMode::Drain).await.unwrap();

        let opened = super::open_host_runtime(&data_dir, project, &project_root)
            .await
            .unwrap();
        let configured_root = opened
            .runtime
            .inner
            .hook_config_paths
            .as_ref()
            .map(|paths| paths.project_root.as_path());

        assert_eq!(
            configured_root
                .map(std::fs::canonicalize)
                .transpose()
                .unwrap(),
            Some(std::fs::canonicalize(&project_root).unwrap())
        );
        opened
            .runtime
            .shutdown(crate::ShutdownMode::Drain)
            .await
            .unwrap();
    }

    #[test]
    fn missing_host_config_is_a_valid_unconfigured_runtime() {
        let directory = tempfile::tempdir().unwrap();
        let routes = load_host_provider_routes(directory.path()).unwrap();
        assert_eq!(routes.routes.len(), 0);
        assert_eq!(routes.providers.len(), 0);
        assert!(routes.default_route.is_none());
        assert!(routes.route_source.is_none());
    }

    #[test]
    fn host_runtime_registers_project_tools_for_the_selected_root() {
        let directory = tempfile::tempdir().unwrap();
        let tools =
            super::host_tool_registrations(ProjectId::new(), directory.path(), directory.path());
        assert_eq!(tools[0].schema().name, "shell");
        assert_eq!(tools[1].schema().name, "project.read_file");
        assert_eq!(tools[2].schema().name, "project.write_file");
        assert_eq!(tools[3].schema().name, "project.set_working_directory");
        assert_eq!(tools[4].schema().name, "web_search");
        assert_eq!(tools[5].schema().name, "project.edit");
        assert_eq!(tools[6].schema().name, "project.grep");
        assert_eq!(tools[7].schema().name, "project.glob");
        assert_eq!(tools[8].schema().name, "project.list_dir");
        assert_eq!(tools[9].schema().name, "project.apply_patch");
        assert_eq!(tools[10].schema().name, "skill");
        assert!(tools.iter().any(|tool| tool.schema().name == "web_fetch"));
        assert!(
            tools
                .iter()
                .any(|tool| tool.schema().name == "project.create_pod")
        );
        assert!(
            tools
                .iter()
                .any(|tool| tool.schema().name == "project.rename_pod")
        );
        assert!(
            tools
                .iter()
                .any(|tool| tool.schema().name == "project.set_seat_pod")
        );
        assert!(
            tools
                .iter()
                .any(|tool| tool.schema().name == "project.update_lead_seat_instructions")
        );
    }

    #[test]
    fn host_runtime_registers_skill_tool_without_a_user_home() {
        let directory = tempfile::tempdir().unwrap();
        let tools = super::host_tool_registrations_with_user_root(
            ProjectId::new(),
            directory.path(),
            directory.path(),
            None,
        );

        assert!(tools.iter().any(|tool| tool.schema().name == "skill"));
    }

    #[test]
    fn initializes_default_oauth_routes_and_never_overwrites_existing_config() {
        let directory = tempfile::tempdir().unwrap();
        let data_dir = directory.path().join("new-data");
        initialize_host_provider_routes(&data_dir).unwrap();
        let path = host_provider_routes_path(&data_dir);
        let contents = fs::read(&path).unwrap();
        let config: serde_json::Value = serde_json::from_slice(&contents).unwrap();
        assert_eq!(config["default_route"], "openai_siwc");
        assert_eq!(config["routes"].as_array().unwrap().len(), 2);
        assert_eq!(config["routes"][0]["endpoint"], "https://api.openai.com/v1");
        assert_eq!(config["routes"][0]["model"], "gpt-6-luna");
        assert_eq!(config["routes"][0]["auth"], "openai_siwc");
        assert_eq!(config["routes"][0]["effort"], "low");
        assert_eq!(config["routes"][0]["max_output_tokens"], 256);
        assert_eq!(config["routes"][0]["connect_timeout_seconds"], 10);
        assert_eq!(config["routes"][0]["stream_idle_timeout_seconds"], 600);
        assert_eq!(config["routes"][1]["endpoint"], "https://api.anthropic.com");
        assert_eq!(config["routes"][1]["model"], "claude-haiku-5-5");
        assert_eq!(config["routes"][1]["auth"], "anthropic_subscription_oauth");
        assert_eq!(config["routes"][1]["effort"], "low");
        assert_eq!(config["routes"][1]["max_output_tokens"], 256);
        assert_eq!(config["routes"][1]["connect_timeout_seconds"], 10);
        assert_eq!(config["routes"][1]["stream_idle_timeout_seconds"], 600);
        let profiles = configured_oauth_profiles(&data_dir).unwrap();
        assert_eq!(profiles.len(), 2);

        fs::write(&path, b"operator-owned config").unwrap();
        initialize_host_provider_routes(&data_dir).unwrap();
        assert_eq!(fs::read(path).unwrap(), b"operator-owned config");
    }

    #[test]
    fn loads_default_route_without_persisting_credentials() {
        let directory = tempfile::tempdir().unwrap();
        fs::write(
            host_provider_routes_path(directory.path()),
            r#"{"default_route":"main","routes":[{"id":"main","provider_id":"openai-main","provider":"openai","endpoint":"https://api.openai.com/v1","model":"gpt-6","effort":"low","max_output_tokens":128}]}"#,
        )
        .unwrap();

        let routes = load_host_provider_routes(directory.path()).unwrap();
        assert_eq!(routes.routes.len(), 1);
        assert_eq!(routes.providers.len(), 1);
        assert_eq!(routes.default_route.unwrap().as_str(), "main");
        assert!(routes.route_source.is_some());
        assert_eq!(routes.request_defaults.len(), 1);
        assert_eq!(routes.route_summaries.len(), 1);
        assert_eq!(routes.route_summaries[0].model, "gpt-6");
        assert_eq!(routes.route_summaries[0].provider_name, "OpenAI");
        assert!(routes.route_summaries[0].has_credential_metadata);
        assert_eq!(
            routes.request_defaults[0].1.effort,
            Some(ProviderEffort::Low)
        );
        assert_eq!(routes.request_defaults[0].1.max_output_tokens, Some(128));
    }

    #[test]
    fn loads_pinned_openrouter_responses_route_without_resolving_credentials() {
        let directory = tempfile::tempdir().unwrap();
        fs::write(
            host_provider_routes_path(directory.path()),
            r#"{"default_route":"openrouter-free","routes":[{"id":"openrouter-free","provider_id":"openrouter","provider":"openrouter","endpoint":"https://openrouter.ai/api/v1","model":"nvidia/nemotron-3-ultra-550b-a55b:free","auth":"api_key"}]}"#,
        )
        .unwrap();

        let routes = load_host_provider_routes(directory.path()).unwrap();
        assert_eq!(routes.routes.len(), 1);
        assert_eq!(routes.providers.len(), 1);
        assert_eq!(routes.route_summaries[0].provider_name, "OpenRouter");
        assert_eq!(
            routes.route_summaries[0].model,
            "nvidia/nemotron-3-ultra-550b-a55b:free"
        );
        assert!(routes.route_summaries[0].has_credential_metadata);
    }

    #[test]
    fn openrouter_model_ids_require_a_valid_namespace_model_and_variant() {
        let provider = super::ProviderKind::Openrouter;
        assert!(valid_model_id(
            provider,
            "nvidia/nemotron-3-ultra-550b-a55b:free"
        ));
        for invalid in [
            "model-without-namespace",
            "/model",
            "namespace/",
            "namespace/model:free:extra",
            "namespace/model/path",
            "namespace/model?query",
        ] {
            assert!(!valid_model_id(provider, invalid), "accepted {invalid}");
        }
    }

    #[test]
    fn openrouter_route_rejects_untrusted_endpoint_and_oauth_auth() {
        let directory = tempfile::tempdir().unwrap();
        let path = host_provider_routes_path(directory.path());
        for (endpoint, auth) in [
            ("https://attacker.example/api/v1", "api_key"),
            ("https://openrouter.ai/api/v1?next=attacker", "api_key"),
            ("https://openrouter.ai/api/v1", "openai_siwc"),
        ] {
            let config = serde_json::json!({
                "default_route": "main",
                "routes": [{
                    "id": "main",
                    "provider_id": "openrouter-main",
                    "provider": "openrouter",
                    "endpoint": endpoint,
                    "model": "nvidia/nemotron-3-ultra-550b-a55b:free",
                    "auth": auth
                }]
            });
            fs::write(&path, serde_json::to_vec(&config).unwrap()).unwrap();
            assert!(matches!(
                load_host_provider_routes(directory.path()),
                Err(HostProviderConfigError::Invalid)
            ));
        }
    }

    #[test]
    fn stream_idle_timeout_distinguishes_omitted_null_and_explicit_value() {
        const ROUTE: &str = r#"{"id":"main","provider_id":"openai-main","provider":"openai","endpoint":"https://api.openai.com/v1","model":"gpt-6"}"#;
        let omitted: RouteEntry = serde_json::from_str(ROUTE).unwrap();
        assert_eq!(
            configured_stream_idle_timeout(omitted.stream_idle_timeout_seconds).unwrap(),
            Some(Duration::from_secs(600))
        );

        let null: RouteEntry =
            serde_json::from_str(&ROUTE.replace('}', ",\"stream_idle_timeout_seconds\":null}"))
                .unwrap();
        assert_eq!(
            configured_stream_idle_timeout(null.stream_idle_timeout_seconds).unwrap(),
            None
        );

        let explicit: RouteEntry =
            serde_json::from_str(&ROUTE.replace('}', ",\"stream_idle_timeout_seconds\":900}"))
                .unwrap();
        assert_eq!(
            configured_stream_idle_timeout(explicit.stream_idle_timeout_seconds).unwrap(),
            Some(Duration::from_mins(15))
        );
    }

    #[test]
    fn connect_timeout_distinguishes_omitted_and_explicit_values() {
        const ROUTE: &str = r#"{"id":"main","provider_id":"openai-main","provider":"openai","endpoint":"https://api.openai.com/v1","model":"gpt-6"}"#;
        let omitted: RouteEntry = serde_json::from_str(ROUTE).unwrap();
        assert_eq!(
            configured_connect_timeout(omitted.connect_timeout_seconds).unwrap(),
            Duration::from_secs(10)
        );

        let explicit: RouteEntry =
            serde_json::from_str(&ROUTE.replace('}', ",\"connect_timeout_seconds\":90}")).unwrap();
        assert_eq!(
            configured_connect_timeout(explicit.connect_timeout_seconds).unwrap(),
            Duration::from_secs(90)
        );
    }

    #[test]
    fn rejects_zero_and_unrepresentable_connect_timeouts() {
        assert!(matches!(
            configured_connect_timeout(0),
            Err(HostProviderConfigError::Invalid)
        ));
        assert!(matches!(
            configured_connect_timeout(u64::MAX),
            Err(HostProviderConfigError::Invalid)
        ));
    }

    #[test]
    fn rejects_zero_connect_timeout_in_route_and_oauth_readers() {
        let directory = tempfile::tempdir().unwrap();
        fs::write(
            host_provider_routes_path(directory.path()),
            r#"{"default_route":"main","routes":[{"id":"main","provider_id":"openai-main","provider":"openai","endpoint":"https://api.openai.com/v1","model":"gpt-6","connect_timeout_seconds":0}]}"#,
        )
        .unwrap();

        assert!(matches!(
            load_host_provider_routes(directory.path()),
            Err(HostProviderConfigError::Invalid)
        ));
        assert!(matches!(
            configured_oauth_profiles(directory.path()),
            Err(HostProviderConfigError::Invalid)
        ));
    }

    #[test]
    fn rejects_zero_and_unrepresentable_stream_idle_timeouts() {
        assert!(matches!(
            configured_stream_idle_timeout(Some(0)),
            Err(HostProviderConfigError::Invalid)
        ));
        assert!(matches!(
            configured_stream_idle_timeout(Some(u64::MAX)),
            Err(HostProviderConfigError::Invalid)
        ));
    }

    #[test]
    fn rejects_zero_stream_idle_timeout_in_route_and_oauth_readers() {
        let directory = tempfile::tempdir().unwrap();
        fs::write(
            host_provider_routes_path(directory.path()),
            r#"{"default_route":"main","routes":[{"id":"main","provider_id":"openai-main","provider":"openai","endpoint":"https://api.openai.com/v1","model":"gpt-6","stream_idle_timeout_seconds":0}]}"#,
        )
        .unwrap();

        assert!(matches!(
            load_host_provider_routes(directory.path()),
            Err(HostProviderConfigError::Invalid)
        ));
        assert!(matches!(
            configured_oauth_profiles(directory.path()),
            Err(HostProviderConfigError::Invalid)
        ));
    }

    #[test]
    fn loads_more_than_thirty_two_valid_routes_in_both_route_readers() {
        let directory = tempfile::tempdir().unwrap();
        let routes = (0..40)
            .map(|index| {
                serde_json::json!({
                    "id": format!("route-{index}"),
                    "provider_id": format!("provider-{index}"),
                    "provider": "openai",
                    "endpoint": "https://api.openai.com/v1",
                    "model": "gpt-6"
                })
            })
            .collect::<Vec<_>>();
        let config = serde_json::json!({
            "default_route": "route-0",
            "routes": routes
        });
        fs::write(
            host_provider_routes_path(directory.path()),
            serde_json::to_vec(&config).unwrap(),
        )
        .unwrap();

        let loaded = load_host_provider_routes(directory.path()).unwrap();
        assert_eq!(loaded.routes.len(), 40);
        assert_eq!(
            configured_oauth_profiles(directory.path()).unwrap().len(),
            0
        );
    }

    #[test]
    fn rejects_oversized_route_config_without_echoing_its_contents() {
        let directory = tempfile::tempdir().unwrap();
        let mut contents = vec![b'x'; super::MAX_CONFIG_BYTES + 1];
        contents.extend_from_slice(b"private-config-marker");
        fs::write(host_provider_routes_path(directory.path()), contents).unwrap();

        let Err(error) = load_host_provider_routes(directory.path()) else {
            panic!("oversized route config should be rejected");
        };
        assert_eq!(
            error.to_string(),
            "could not read provider route configuration"
        );
        assert!(!error.to_string().contains("private-config-marker"));
    }

    #[test]
    fn rejects_zero_route_output_token_cap() {
        let directory = tempfile::tempdir().unwrap();
        fs::write(
            host_provider_routes_path(directory.path()),
            r#"{"default_route":"main","routes":[{"id":"main","provider_id":"openai-main","provider":"openai","endpoint":"https://api.openai.com/v1","model":"gpt-6","max_output_tokens":0}]}"#,
        )
        .unwrap();

        assert!(matches!(
            load_host_provider_routes(directory.path()),
            Err(HostProviderConfigError::Invalid)
        ));
    }

    #[test]
    fn rejects_missing_default_and_unsafe_endpoint_without_echoing_config() {
        let directory = tempfile::tempdir().unwrap();
        fs::write(
            host_provider_routes_path(directory.path()),
            r#"{"default_route":"unknown","routes":[{"id":"main","provider_id":"p","provider":"openai","endpoint":"http://example.com/v1","model":"m"}]}"#,
        )
        .unwrap();
        let Err(error) = load_host_provider_routes(directory.path()) else {
            panic!("invalid host route config should be rejected");
        };
        assert!(matches!(error, HostProviderConfigError::Invalid));
        assert_eq!(error.to_string(), "provider route configuration is invalid");
    }

    #[test]
    fn rejects_credentials_embedded_in_provider_endpoint() {
        let directory = tempfile::tempdir().unwrap();
        fs::write(
            host_provider_routes_path(directory.path()),
            r#"{"default_route":"main","routes":[{"id":"main","provider_id":"p","provider":"openai","endpoint":"https://user:secret@example.test/v1","model":"m"}]}"#,
        )
        .unwrap();

        let Err(error) = load_host_provider_routes(directory.path()) else {
            panic!("endpoint credentials must not be accepted");
        };
        assert_eq!(error.to_string(), "provider route configuration is invalid");
    }

    #[test]
    fn malformed_route_json_retains_parse_cause_without_echoing_config() {
        use std::error::Error as _;

        let directory = tempfile::tempdir().unwrap();
        fs::write(host_provider_routes_path(directory.path()), b"not json").unwrap();

        let Err(error) = load_host_provider_routes(directory.path()) else {
            panic!("malformed route config should be rejected");
        };
        assert_eq!(error.to_string(), "provider route configuration is invalid");
        assert!(
            error
                .source()
                .is_some_and(|source| source.downcast_ref::<serde_json::Error>().is_some())
        );
    }

    #[test]
    fn missing_oauth_profile_fails_closed_without_initializing_keychain() {
        let directory = tempfile::tempdir().unwrap();
        fs::write(
            host_provider_routes_path(directory.path()),
            r#"{"default_route":"main","routes":[{"id":"main","provider_id":"openai-main","provider":"openai","endpoint":"https://api.openai.com/v1","model":"gpt-6","auth":"openai_siwc"}]}"#,
        )
        .unwrap();

        let profiles = super::configured_oauth_profiles(directory.path()).unwrap();
        assert_eq!(profiles.len(), 1);
        assert_eq!(profiles[0].route_id, "main");
        assert!(!directory.path().join("provider-auth.json").exists());
        let routes =
            super::load_host_provider_routes_with_siwc_policy(directory.path(), true, |_| {
                panic!("route loading without auth metadata must not initialize the SIWC Keychain")
            })
            .unwrap();
        assert!(routes.routes[0].credential.is_none());
        assert!(!routes.route_summaries[0].has_credential_metadata);
    }

    #[test]
    fn explicit_oauth_route_rejects_malformed_auth_metadata() {
        let directory = tempfile::tempdir().unwrap();
        fs::write(
            host_provider_routes_path(directory.path()),
            r#"{"default_route":"main","routes":[{"id":"main","provider_id":"openai-main","provider":"openai","endpoint":"https://api.openai.com/v1","model":"gpt-6","auth":"openai_siwc"}]}"#,
        )
        .unwrap();
        fs::write(
            directory.path().join("provider-auth.json"),
            r#"{"version":1,"profiles":{"main":{"provider":"anthropic","credential_ref":"opaque-ref"}}}"#,
        )
        .unwrap();
        assert!(matches!(
            load_host_provider_routes(directory.path()),
            Err(HostProviderConfigError::AuthMetadata(_))
        ));
    }

    #[test]
    fn oauth_route_retains_auth_metadata_cause_without_changing_message() {
        use std::error::Error as _;

        let directory = tempfile::tempdir().unwrap();
        fs::write(
            host_provider_routes_path(directory.path()),
            r#"{"default_route":"main","routes":[{"id":"main","provider_id":"openai-main","provider":"openai","endpoint":"https://api.openai.com/v1","model":"gpt-6","auth":"openai_siwc"}]}"#,
        )
        .unwrap();
        fs::write(directory.path().join("provider-auth.json"), b"not json").unwrap();

        let Err(error) = load_host_provider_routes(directory.path()) else {
            panic!("malformed auth metadata should be rejected");
        };
        assert_eq!(error.to_string(), "provider route configuration is invalid");
        let auth_error = error.source().expect("auth metadata error is retained");
        assert!(
            auth_error
                .source()
                .is_some_and(|source| source.downcast_ref::<serde_json::Error>().is_some())
        );
    }

    #[test]
    fn explicit_oauth_route_loads_present_auth_profile_metadata() {
        let directory = tempfile::tempdir().unwrap();
        fs::write(
            host_provider_routes_path(directory.path()),
            r#"{"default_route":"main","routes":[{"id":"main","provider_id":"openai-main","provider":"openai","endpoint":"https://api.openai.com/v1","model":"gpt-6","auth":"openai_siwc"}]}"#,
        )
        .unwrap();
        fs::write(
            directory.path().join("provider-auth.json"),
            r#"{"version":1,"profiles":{"main":{"provider":"openai","credential_ref":"opaque-ref"}}}"#,
        )
        .unwrap();

        let profiles = super::configured_oauth_profiles(directory.path()).unwrap();
        assert_eq!(profiles.len(), 1);
        assert_eq!(profiles[0].route_id, "main");
    }

    #[test]
    fn scratch_capture_with_oauth_metadata_does_not_initialize_siwc_keychain() {
        let directory = tempfile::tempdir().unwrap();
        fs::write(
            host_provider_routes_path(directory.path()),
            r#"{"default_route":"main","routes":[{"id":"main","provider_id":"openai-main","provider":"openai","endpoint":"https://api.openai.com/v1","model":"gpt-6","auth":"openai_siwc"}]}"#,
        )
        .unwrap();
        fs::write(
            directory.path().join("provider-auth.json"),
            r#"{"version":1,"profiles":{"main":{"provider":"openai","credential_ref":"opaque-ref"}}}"#,
        )
        .unwrap();

        let routes =
            super::load_host_provider_routes_with_siwc_policy(directory.path(), false, |_| {
                panic!("scratch capture must not construct the SIWC Keychain manager")
            })
            .unwrap();

        assert!(routes.routes[0].credential.is_some());
        assert!(routes.route_summaries[0].has_credential_metadata);
        assert!(!directory.path().join("oauth-refresh-locks").exists());
    }

    #[test]
    fn oauth_auth_kind_cannot_be_used_with_the_other_provider() {
        let directory = tempfile::tempdir().unwrap();
        fs::write(
            host_provider_routes_path(directory.path()),
            r#"{"default_route":"main","routes":[{"id":"main","provider_id":"anthropic-main","provider":"anthropic","endpoint":"https://api.anthropic.com","model":"claude","auth":"openai_siwc"}]}"#,
        )
        .unwrap();

        assert!(matches!(
            super::configured_oauth_profiles(directory.path()),
            Err(HostProviderConfigError::Invalid)
        ));
    }
}

#[cfg(test)]
#[path = "host_config_acceptance.rs"]
mod acceptance;
