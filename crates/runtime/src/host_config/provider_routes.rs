//! Host-owned provider route configuration loaded from the private Runtime data directory.

#[path = "runtime_open.rs"]
mod runtime_open;
pub use runtime_open::{open_host_runtime, open_project_free_host_runtime};

use hull_core::{ContentHash, ProjectRelativePath, SourceRevision};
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
    collections::HashSet,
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
use url::Url;

use crate::auth::{self, AuthProvider};
pub use crate::project_mcp_config::HostMcpConfigError;
use crate::project_mcp_config::load_project_mcp_servers;
pub use crate::tools::host_tool_registrations;
use crate::{ProviderRegistration, Runtime, RuntimeError};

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
      "max_output_tokens": 8192,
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
      "max_output_tokens": 8192,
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

impl RouteFile {
    fn read(path: &Path) -> Result<Option<(Self, Vec<u8>)>, HostProviderConfigError> {
        let contents = match read_route_config(path) {
            Ok(contents) => contents,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(HostProviderConfigError::Read(error)),
        };
        let file: Self =
            serde_json::from_slice(&contents).map_err(HostProviderConfigError::InvalidJson)?;
        file.validate()?;
        Ok(Some((file, contents)))
    }

    fn validate(&self) -> Result<(), HostProviderConfigError> {
        if self.routes.is_empty() {
            return Err(HostProviderConfigError::Invalid);
        }

        let mut route_ids = HashSet::new();
        let mut provider_ids = HashSet::new();
        for route in &self.routes {
            if !valid_token(&route.id)
                || !valid_token(&route.provider_id)
                || !valid_model_id(route.provider, &route.model)
                || !valid_endpoint(&route.endpoint)
                || !route_ids.insert(route.id.as_str())
                || !provider_ids.insert(route.provider_id.as_str())
                || route.max_output_tokens == Some(0)
            {
                return Err(HostProviderConfigError::Invalid);
            }
            configured_connect_timeout(route.connect_timeout_seconds)?;
            configured_stream_idle_timeout(route.stream_idle_timeout_seconds)?;

            let auth = route.auth.unwrap_or(RouteAuth::ApiKey);
            let endpoint_matches = match (route.provider, auth) {
                (ProviderKind::Openai | ProviderKind::Anthropic, RouteAuth::ApiKey) => true,
                (ProviderKind::Openrouter, RouteAuth::ApiKey) => {
                    is_openrouter_endpoint(&route.endpoint)
                }
                (ProviderKind::Openai, RouteAuth::OpenaiSiwc) => {
                    is_openai_endpoint(&route.endpoint)
                }
                (ProviderKind::Anthropic, RouteAuth::AnthropicSubscriptionOauth) => {
                    is_anthropic_endpoint(&route.endpoint)
                }
                _ => false,
            };
            if !endpoint_matches {
                return Err(HostProviderConfigError::Invalid);
            }
        }

        if !self
            .routes
            .iter()
            .any(|route| route.id == self.default_route)
        {
            return Err(HostProviderConfigError::Invalid);
        }
        Ok(())
    }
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
pub(super) fn load_host_provider_routes_with_siwc_policy(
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
                (ProviderKind::Openai, RouteAuth::OpenaiSiwc) => {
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
mod tests;

#[cfg(test)]
#[path = "../host_config_acceptance.rs"]
mod acceptance;
