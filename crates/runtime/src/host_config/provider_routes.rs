//! Host-owned provider route configuration loaded from the private Runtime data directory.

mod route_config;
#[path = "runtime_open.rs"]
mod runtime_open;
pub(crate) use route_config::valid_endpoint;
use route_config::{
    ProviderKind, RouteAuth, RouteFile, configured_connect_timeout, configured_stream_idle_timeout,
    read_route_config,
};
#[cfg(test)]
use route_config::{RouteEntry, valid_model_id};
pub use runtime_open::{open_host_runtime, open_project_free_host_runtime};

use hull_core::{ContentHash, ProjectRelativePath, SourceRevision};
use hull_providers::{
    CredentialRef, ProviderEffort, ProviderId, Route, RouteId,
    adapters::{
        AnthropicAdapter, AnthropicOAuthSessionManager, AuthError, ChatCompletionsAdapter,
        CredentialSource, EnvCredentialSource, OAuthError, OpenAiAdapter, OpenAiSiwcSessionManager,
        Secret,
    },
};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    sync::Arc,
};
use thiserror::Error;

use crate::auth::{self, AuthProvider};
pub use crate::project_mcp_config::HostMcpConfigError;
use crate::project_mcp_config::load_project_mcp_servers;
pub use crate::tools::host_tool_registrations;
use crate::{ProviderRegistration, Runtime, RuntimeError};

const CONFIG_FILE: &str = "provider-routes.json";
const CONFIG_SOURCE: &str = "hull-cli/provider-routes.json";
struct UnavailableCredentials;

impl CredentialSource for UnavailableCredentials {
    fn resolve(&self, _reference: &CredentialRef) -> Result<Secret, AuthError> {
        Err(AuthError::unavailable())
    }
}

const DEFAULT_OAUTH_ROUTES: &str = r#"{
  "default_route": "openai_siwc",
  "routes": [
    {
      "id": "openai_siwc",
      "provider_id": "openai-siwc",
      "provider": "openai",
      "endpoint": "https://api.openai.com/v1",
      "model": "OPENAI_DEFAULT_MODEL",
      "auth": "openai_siwc",
      "effort": "low",
      "max_output_tokens": 8192,
      "connect_timeout_seconds": 10,
      "stream_idle_timeout_seconds": 600
    },
    {
      "id": "anthropic_subscription_oauth",
      "provider_id": "anthropic-subscription",
      "provider": "anthropic",
      "endpoint": "https://api.anthropic.com",
      "model": "ANTHROPIC_DEFAULT_MODEL",
      "auth": "anthropic_subscription_oauth",
      "effort": "low",
      "max_output_tokens": 8192,
      "connect_timeout_seconds": 10,
      "stream_idle_timeout_seconds": 600
    }
  ]
}"#;

fn default_oauth_routes() -> String {
    DEFAULT_OAUTH_ROUTES
        .replace("OPENAI_DEFAULT_MODEL", hull_providers::DEFAULT_OPENAI_MODEL)
        .replace(
            "ANTHROPIC_DEFAULT_MODEL",
            hull_providers::DEFAULT_ANTHROPIC_MODEL,
        )
}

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

impl HostProviderRoutes {
    pub(crate) fn settings(&self) -> HostProviderRouteSettings {
        HostProviderRouteSettings {
            default_route: self.default_route.clone(),
            route_source: self.route_source.clone(),
            request_defaults: self.request_defaults.clone(),
            configured_routes: self.routes.iter().map(|route| route.id.clone()).collect(),
            route_summaries: self.route_summaries.clone(),
        }
    }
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
    /// Credential metadata exists, or the route explicitly needs no credentials.
    pub authentication_configured: bool,
}

/// A Store-backed Runtime opened with the host's configured provider routes.
pub struct OpenHostRuntime {
    pub runtime: Runtime,
    pub route_settings: HostProviderRouteSettings,
    /// File name an older database was moved to when Hull started with empty data.
    pub data_reset: Option<String>,
}

/// Safe failure categories for opening the app-compatible Store and provider Runtime.
#[derive(Debug, Error)]
pub enum OpenHostRuntimeError {
    #[error("Hull moved old data to {backup} before startup failed: {source}")]
    DataReset {
        backup: String,
        #[source]
        source: Box<OpenHostRuntimeError>,
    },
    #[error("could not open the Hull Store: {0}")]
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

impl From<hull_store::StoreError> for OpenHostRuntimeError {
    fn from(error: hull_store::StoreError) -> Self {
        match error {
            hull_store::StoreError::DataReset { backup, source } => Self::DataReset {
                backup,
                source: Box::new(Self::Store(*source)),
            },
            error => Self::Store(error),
        }
    }
}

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
    OAuthSession(#[source] OAuthError),
    #[error("provider route configuration could not be fingerprinted")]
    Fingerprint,
    #[error("provider route configuration could not be refreshed in Runtime")]
    Runtime(#[source] RuntimeError),
}

/// Configured route profiles eligible for Hull-managed OAuth login.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OAuthRouteProfile {
    pub provider: AuthProvider,
    pub route_id: String,
}

/// Loads provider routes from `provider-routes.json` in `data_dir`.
///
/// The file format is `{"default_route":"route-id","routes":[{"id":"route-id",
/// "provider_id":"openai-primary","provider":"openai","endpoint":
/// "https://api.openai.com/v1","model":"model-name","auth":"api_key"}]}`. The optional
/// `auth` is `api_key` (the legacy default), `openai_siwc`, or
/// `anthropic_subscription_oauth`. The `openrouter` provider supports only `api_key`, uses the
/// `OpenRouter` Responses API endpoint, and reads its key only from `OPENROUTER_API_KEY`. The
/// `chat_completions` provider speaks the Chat Completions wire format to any compatible server:
/// `preset` (`ollama`, `lmstudio`, `openrouter`, `groq`, `deepseek`, `together`, `gemini`) fills
/// `endpoint` and `api_key_env`, which name the base URL and the environment variable holding the
/// key (none for local servers). Model IDs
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
pub(super) fn load_host_provider_routes_with_siwc_policy(
    data_dir: &Path,
    allow_siwc_keychain: bool,
    new_siwc_manager: impl Fn(
        &Path,
    )
        -> Result<OpenAiSiwcSessionManager, hull_providers::adapters::OAuthError>,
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
    )
        -> Result<OpenAiSiwcSessionManager, hull_providers::adapters::OAuthError>,
    openrouter_credentials: &Arc<dyn CredentialSource>,
) -> Result<HostProviderRoutes, HostProviderConfigError> {
    let Some((file, contents)) = RouteFile::read(&host_provider_routes_path(data_dir))? else {
        return Ok(HostProviderRoutes {
            routes: Vec::new(),
            providers: Vec::new(),
            default_route: None,
            route_source: None,
            request_defaults: Vec::new(),
            route_summaries: Vec::new(),
        });
    };

    let mut routes = Vec::with_capacity(file.routes.len());
    let mut providers = Vec::with_capacity(file.routes.len());
    let mut request_defaults = Vec::with_capacity(file.routes.len());
    let mut route_summaries = Vec::with_capacity(file.routes.len());
    for entry in file.routes {
        let provider_id = ProviderId::from(entry.provider_id.as_str());
        let route_id = RouteId::from(entry.id.as_str());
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
                (ProviderKind::Openrouter, RouteAuth::ApiKey) => (
                    Some(CredentialRef::from(entry.provider_id.as_str())),
                    Arc::new(OpenAiAdapter::new_with_timeouts(
                        provider_id.clone(),
                        entry.endpoint.clone(),
                        Arc::clone(openrouter_credentials),
                        connect_timeout,
                        stream_idle_timeout,
                    )),
                ),
                (ProviderKind::ChatCompletions, RouteAuth::ApiKey) => (
                    entry
                        .api_key_env
                        .is_some()
                        .then(|| CredentialRef::from(entry.provider_id.as_str())),
                    Arc::new(ChatCompletionsAdapter::new(
                        provider_id.clone(),
                        entry.endpoint.clone(),
                        entry.api_key_env.clone().map(|variable| {
                            Arc::new(EnvCredentialSource::named(variable))
                                as Arc<dyn CredentialSource>
                        }),
                        connect_timeout,
                        stream_idle_timeout,
                    )),
                ),
                (ProviderKind::Openai, RouteAuth::OpenaiSiwc) => {
                    let credential =
                        auth::route_credential_reference(data_dir, AuthProvider::OpenAi, &entry.id)
                            .map_err(HostProviderConfigError::AuthMetadata)?;
                    let adapter: Arc<dyn hull_providers::Provider> = match credential {
                        Some(_) if allow_siwc_keychain => {
                            let sessions = Arc::new(
                                new_siwc_manager(&data_dir.join("oauth-refresh-locks"))
                                    .map_err(HostProviderConfigError::OAuthSession)?,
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
                (ProviderKind::Anthropic, RouteAuth::AnthropicSubscriptionOauth) => {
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
                                .map_err(HostProviderConfigError::OAuthSession)?,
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
        let authentication_configured = credential_ref.is_some()
            || (matches!(entry.provider, ProviderKind::ChatCompletions)
                && entry.api_key_env.is_none());
        let route = Route::new(
            route_id.clone(),
            provider_id.clone(),
            entry.endpoint.clone(),
            entry.model.clone(),
            credential_ref,
        );
        // Only validated local metadata establishes this condition. Generic provider failures
        // and expired access-token timestamps must not be reclassified as missing sign-in.
        let adapter = if oauth_provider.is_some() && !authentication_configured {
            Arc::new(super::missing_oauth_profile::MissingOAuthProfile::new(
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
            provider_name: match entry.provider {
                ProviderKind::Openai => "OpenAI",
                ProviderKind::Anthropic => "Anthropic",
                ProviderKind::Openrouter => "OpenRouter",
                ProviderKind::ChatCompletions => "OpenAI-compatible",
            },
            oauth_provider,
            authentication_configured,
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
    let Some((file, _)) = RouteFile::read(&host_provider_routes_path(data_dir))? else {
        return Ok(Vec::new());
    };
    Ok(file
        .routes
        .into_iter()
        .filter_map(
            |route| match (route.provider, route.auth.unwrap_or(RouteAuth::ApiKey)) {
                (ProviderKind::Openai, RouteAuth::OpenaiSiwc) => Some(OAuthRouteProfile {
                    provider: AuthProvider::OpenAi,
                    route_id: route.id,
                }),
                (ProviderKind::Anthropic, RouteAuth::AnthropicSubscriptionOauth) => {
                    Some(OAuthRouteProfile {
                        provider: AuthProvider::Anthropic,
                        route_id: route.id,
                    })
                }
                _ => None,
            },
        )
        .collect())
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
    if host_provider_routes_path(data_dir).exists() {
        return Ok(());
    }
    fs::create_dir_all(data_dir).map_err(HostProviderConfigError::Read)?;
    let mut file =
        tempfile::NamedTempFile::new_in(data_dir).map_err(HostProviderConfigError::Read)?;
    file.write_all(default_oauth_routes().as_bytes())
        .map_err(HostProviderConfigError::Read)?;
    match file.persist_noclobber(host_provider_routes_path(data_dir)) {
        Ok(_) => Ok(()),
        Err(error) if error.error.kind() == std::io::ErrorKind::AlreadyExists => Ok(()),
        Err(error) => Err(HostProviderConfigError::Read(error.error)),
    }
}

/// Makes `route_id` the default route. The file is re-read first so other edits are kept.
pub(crate) fn set_default_route(
    data_dir: &Path,
    route_id: &RouteId,
) -> Result<(), HostProviderConfigError> {
    initialize_host_provider_routes(data_dir)?;
    let path = host_provider_routes_path(data_dir);
    let mut config: serde_json::Value =
        serde_json::from_slice(&read_route_config(&path).map_err(HostProviderConfigError::Read)?)
            .map_err(HostProviderConfigError::InvalidJson)?;
    let route_exists = config["routes"].as_array().is_some_and(|routes| {
        routes
            .iter()
            .any(|route| route["id"].as_str() == Some(route_id.as_str()))
    });
    if !route_exists {
        return Err(HostProviderConfigError::Invalid);
    }
    config["default_route"] = route_id.as_str().into();
    let bytes = serde_json::to_vec_pretty(&config).map_err(HostProviderConfigError::InvalidJson)?;
    write_atomically(&path, &bytes).map_err(HostProviderConfigError::Read)
}

/// Replaces `path` with `bytes` through a temporary file in the same directory, so a reader sees
/// the old file or the new one and never a partial write.
pub(crate) fn write_atomically(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let directory = path.parent().ok_or_else(|| {
        std::io::Error::new(std::io::ErrorKind::InvalidInput, "path has no parent")
    })?;
    fs::create_dir_all(directory)?;
    let mut file = tempfile::NamedTempFile::new_in(directory)?;
    file.write_all(bytes)?;
    file.as_file().sync_all()?;
    file.persist(path).map_err(|error| error.error)?;
    Ok(())
}

#[cfg(test)]
mod tests;

#[cfg(test)]
#[path = "../host_config_acceptance.rs"]
mod acceptance;
