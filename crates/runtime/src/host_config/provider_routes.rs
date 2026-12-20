//! Host-owned provider route configuration loaded from the private Runtime data directory.

mod catalog;
mod route_config;
mod runtime_open;
pub(crate) use catalog::ensure_catalog_route;
pub(crate) use hull_providers::valid_endpoint;
use hull_providers::{ProviderKind, RouteAuth, RouteFile, RouteSession, resolve_route};
pub(crate) use route_config::RouteEditor;
use route_config::read_routes;
pub use runtime_open::{open_host_runtime, open_project_free_host_runtime};

use hull_providers::{
    CredentialRef, DEFAULT_CONNECT_TIMEOUT_SECONDS, DEFAULT_STREAM_IDLE_TIMEOUT_SECONDS,
    ProviderEffort, ProviderId, Route, RouteId,
    adapters::{
        AnthropicOAuthSessionManager, CredentialSource, EnvCredentialSource, OAuthError,
        OpenAiSiwcSessionManager,
    },
};
use std::{
    collections::HashMap,
    fs,
    io::Write,
    path::{Path, PathBuf},
    sync::Arc,
};
use thiserror::Error;

use crate::auth::{self, AuthProvider};
pub use crate::project_mcp_config::HostMcpConfigError;
use crate::seat_model::catalog_cache::complete_cached_models;
pub use crate::tools::host_tool_registrations;
use crate::{ProviderRegistration, Runtime, RuntimeError};

const CONFIG_FILE: &str = "provider-routes.json";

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
      "effort": "low"
    },
    {
      "id": "anthropic_subscription_oauth",
      "provider_id": "anthropic-subscription",
      "provider": "anthropic",
      "endpoint": "https://api.anthropic.com",
      "model": "ANTHROPIC_DEFAULT_MODEL",
      "auth": "anthropic_subscription_oauth",
      "effort": "low"
    }
  ]
}"#;

/// The seeded subscription route for `provider`, as a JSON route entry.
pub(crate) fn default_oauth_route(
    provider: AuthProvider,
) -> Result<serde_json::Value, HostProviderConfigError> {
    let id = match provider {
        AuthProvider::OpenAi => "openai_siwc",
        AuthProvider::Anthropic => "anthropic_subscription_oauth",
    };
    let defaults: serde_json::Value = serde_json::from_str(&default_oauth_routes())
        .map_err(HostProviderConfigError::InvalidJson)?;
    defaults["routes"]
        .as_array()
        .and_then(|routes| routes.iter().find(|route| route["id"] == id))
        .cloned()
        .ok_or(HostProviderConfigError::Invalid)
}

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
#[derive(Clone, Eq, PartialEq)]
pub(crate) struct CatalogIdentity {
    pub provider: ProviderKind,
    pub auth: RouteAuth,
    pub endpoint: String,
    pub api_key_env: Option<String>,
    pub credential: Option<CredentialRef>,
}

pub struct HostProviderRoutes {
    pub(crate) catalog_identities: Vec<(RouteId, CatalogIdentity)>,
    pub routes: Vec<Route>,
    pub providers: Vec<ProviderRegistration>,
    pub default_route: Option<RouteId>,
    pub request_defaults: Vec<(RouteId, ProviderRequestDefaults)>,
    pub route_summaries: Vec<ConfiguredRouteSummary>,
    pub seat_preference: crate::SeatPreference,
}

impl HostProviderRoutes {
    fn empty() -> Self {
        Self {
            catalog_identities: Vec::new(),
            routes: Vec::new(),
            providers: Vec::new(),
            default_route: None,
            request_defaults: Vec::new(),
            route_summaries: Vec::new(),
            seat_preference: crate::SeatPreference::default(),
        }
    }

    pub(crate) fn settings(&self) -> HostProviderRouteSettings {
        HostProviderRouteSettings {
            default_route: self.default_route.clone(),
            request_defaults: self.request_defaults.clone(),
            configured_routes: self.routes.iter().map(|route| route.id.clone()).collect(),
            route_summaries: self.route_summaries.clone(),
            provider_config_unavailable: false,
        }
    }
}

/// Immutable host-side route selection data retained alongside the loaded Runtime.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct HostProviderRouteSettings {
    pub default_route: Option<RouteId>,
    pub request_defaults: Vec<(RouteId, ProviderRequestDefaults)>,
    pub configured_routes: Vec<RouteId>,
    pub route_summaries: Vec<ConfiguredRouteSummary>,
    /// Startup ignored an unreadable or invalid route file and installed no providers.
    pub provider_config_unavailable: bool,
}

/// Non-secret route details for user-facing model and setup status.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ConfiguredRouteSummary {
    pub id: RouteId,
    pub provider_id: String,
    /// Base route whose OAuth profile is shared, if this route is an alias.
    pub credential_route: Option<RouteId>,
    pub model: String,
    pub enabled: bool,
    pub provider_name: &'static str,
    pub oauth_provider: Option<AuthProvider>,
    /// Whether the configured adapter explicitly accepts requests without a credential.
    pub allows_keyless: bool,
    pub has_credential_metadata: bool,
    /// Whether the route's adapter sends a provider effort parameter.
    pub supports_effort: bool,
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
    #[error("could not open the Hull Store: {source}")]
    CoordinatorBusy {
        /// The CLI offers its specific recovery message only for direct coordinator contention.
        direct: bool,
        #[source]
        source: Box<dyn std::error::Error + Send + Sync>,
    },
    #[error("could not open the Hull Store: {source}")]
    SqliteTooOld {
        #[source]
        source: Box<dyn std::error::Error + Send + Sync>,
    },
    #[error("data was written by a newer Hull (database schema {found}; app schema {current})")]
    NewerData { found: i64, current: i64 },
    #[error("could not open the Hull Store: {source}")]
    DataUnavailable {
        #[source]
        source: Box<dyn std::error::Error + Send + Sync>,
    },
    #[error("project MCP configuration could not be loaded")]
    McpConfig(#[source] HostMcpConfigError),
    #[error("project root is unavailable")]
    ProjectRoot(#[source] std::io::Error),
    #[error("could not start the Hull Runtime")]
    Runtime(#[source] RuntimeError),
}

impl OpenHostRuntimeError {
    pub(super) fn data_open(error: hull_store::StoreError) -> Self {
        if let hull_store::StoreError::Open(hull_store::StoreOpenError::NewerData { found }) =
            &error
        {
            return Self::NewerData {
                found: *found,
                current: hull_store::CURRENT_SCHEMA_VERSION,
            };
        }
        let direct = matches!(
            error,
            hull_store::StoreError::Open(hull_store::StoreOpenError::CoordinatorAlreadyRunning)
        );
        if error.is_kind(&hull_store::StoreError::Open(
            hull_store::StoreOpenError::CoordinatorAlreadyRunning,
        )) {
            Self::CoordinatorBusy {
                direct,
                source: Box::new(error),
            }
        } else if error.is_kind(&hull_store::StoreError::Open(
            hull_store::StoreOpenError::SqliteTooOld {
                found: String::new(),
            },
        )) {
            Self::SqliteTooOld {
                source: Box::new(error),
            }
        } else {
            Self::DataUnavailable {
                source: Box::new(error),
            }
        }
    }

    fn from_store_open(error: hull_store::StoreError) -> Self {
        match error {
            hull_store::StoreError::Open(hull_store::StoreOpenError::DataReset {
                backup,
                source,
            }) => Self::DataReset {
                backup,
                source: Box::new(Self::data_open(*source)),
            },
            error => Self::data_open(error),
        }
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ProviderRequestDefaults {
    pub effort: Option<ProviderEffort>,
    pub max_output_tokens: Option<u32>,
}

/// A safe configuration-loading error that does not include config values or credentials.
#[derive(Debug, Error)]
pub enum HostProviderConfigError {
    #[error("Provider settings could not be read.")]
    Read(#[source] std::io::Error),
    #[error("Provider settings are invalid.")]
    Invalid,
    #[error("Provider settings are invalid.")]
    InvalidJson(#[source] serde_json::Error),
    #[error("Provider settings are invalid.")]
    AuthMetadata(#[source] auth::AuthError),
    #[error("Provider settings are invalid.")]
    OAuthSession(#[source] OAuthError),
    #[error("Models were saved, but provider settings could not be refreshed.")]
    ModelsSavedRefreshFailed,
    #[error("Provider settings could not be refreshed.")]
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
/// provider-specific and require a Hull-managed credential bound to the route. API keys
/// remain in the provider's credential source, not in this file. A missing
/// `connect_timeout_seconds` defaults to 10 seconds and must be positive. The
/// `stream_idle_timeout_seconds` field defaults to 600 seconds. Set it to `null` to disable only
/// the stream read-idle timeout for that route. Explicit cancellation remains active. These are
/// Hull policy defaults, not provider guarantees about maximum thinking time. A missing file means
/// routes are not yet configured.
///
/// # Errors
/// Returns an error for unreadable files or invalid route entries. A stale default selection is
/// retained as unavailable so Runtime can recover it after sign-in.
pub fn load_host_provider_routes(
    data_dir: &Path,
) -> Result<HostProviderRoutes, HostProviderConfigError> {
    load_host_provider_routes_with_manager_factory(data_dir, OpenAiSiwcSessionManager::new)
}

pub(super) fn load_host_provider_routes_with_manager_factory(
    data_dir: &Path,
    new_siwc_manager: impl Fn(
        &Path,
    )
        -> Result<OpenAiSiwcSessionManager, hull_providers::adapters::OAuthError>,
) -> Result<HostProviderRoutes, HostProviderConfigError> {
    let openrouter_credentials: Arc<dyn CredentialSource> =
        Arc::new(EnvCredentialSource::openrouter());
    load_host_provider_routes_with_sources(data_dir, new_siwc_manager, &openrouter_credentials)
}

#[expect(
    clippy::too_many_lines,
    reason = "Route validation, adapter selection, and route registration must remain one configuration transaction."
)]
fn load_host_provider_routes_with_sources(
    data_dir: &Path,
    new_siwc_manager: impl Fn(
        &Path,
    )
        -> Result<OpenAiSiwcSessionManager, hull_providers::adapters::OAuthError>,
    openrouter_credentials: &Arc<dyn CredentialSource>,
) -> Result<HostProviderRoutes, HostProviderConfigError> {
    if let Err(error) = drop_copied_defaults(data_dir) {
        // A symlinked, read-only or invalid file still loads, or reports its own error, below.
        tracing::warn!(%error, "provider routes kept their copied defaults");
    }
    let Some((file, _)) = read_routes(&host_provider_routes_path(data_dir))? else {
        return Ok(HostProviderRoutes::empty());
    };

    let mut catalog_identities = Vec::with_capacity(file.routes.len());
    let mut routes = Vec::with_capacity(file.routes.len());
    let mut providers = Vec::with_capacity(file.routes.len());
    let mut request_defaults = Vec::with_capacity(file.routes.len());
    let mut route_summaries = Vec::with_capacity(file.routes.len());
    let mut cached_models = Vec::new();
    let mut openai_sessions = HashMap::new();
    let mut anthropic_sessions = HashMap::new();
    let seat_preference = crate::SeatPreference::from_name(file.seat_preference.as_deref());
    for entry in file.routes {
        let provider_id = ProviderId::from(entry.provider_id.as_str());
        let route_id = RouteId::from(entry.id.as_str());
        let auth_mode = entry.auth.unwrap_or(RouteAuth::ApiKey);
        let oauth_provider = match auth_mode {
            RouteAuth::OpenaiSiwc => Some(AuthProvider::OpenAi),
            RouteAuth::AnthropicSubscriptionOauth => Some(AuthProvider::Anthropic),
            RouteAuth::ApiKey => None,
        };
        let credential_ref = if let Some(provider) = oauth_provider {
            auth::route_credential_reference(
                data_dir,
                provider,
                entry.credential_route.as_deref().unwrap_or(&entry.id),
            )
            .map_err(HostProviderConfigError::AuthMetadata)?
        } else if let Some(reference) = entry.credential_ref.as_deref() {
            Some(CredentialRef::from(reference))
        } else if !matches!(entry.provider, ProviderKind::ChatCompletions)
            || entry.api_key_env.is_some()
        {
            Some(CredentialRef::from(entry.provider_id.as_str()))
        } else {
            None
        };
        let session = match (auth_mode, credential_ref.is_some()) {
            (RouteAuth::OpenaiSiwc, true) => {
                let credential = credential_ref
                    .clone()
                    .ok_or(HostProviderConfigError::Invalid)?;
                let session = match openai_sessions.get(&credential) {
                    Some(session) => Arc::clone(session),
                    None => {
                        let session = Arc::new(
                            new_siwc_manager(data_dir)
                                .map_err(HostProviderConfigError::OAuthSession)?,
                        );
                        openai_sessions.insert(credential, Arc::clone(&session));
                        session
                    }
                };
                RouteSession::OpenAi(session)
            }
            (RouteAuth::AnthropicSubscriptionOauth, true) => {
                let credential = credential_ref
                    .clone()
                    .ok_or(HostProviderConfigError::Invalid)?;
                let session = match anthropic_sessions.get(&credential) {
                    Some(session) => Arc::clone(session),
                    None => {
                        let session = Arc::new(
                            AnthropicOAuthSessionManager::new(data_dir)
                                .map_err(HostProviderConfigError::OAuthSession)?,
                        );
                        anthropic_sessions.insert(credential, Arc::clone(&session));
                        session
                    }
                };
                RouteSession::Anthropic(session)
            }
            _ => RouteSession::None,
        };
        let adapter = resolve_route(data_dir, &entry, openrouter_credentials, session)
            .map_err(|_| HostProviderConfigError::Invalid)?;
        let has_credential_metadata = credential_ref.is_some();
        let catalog_identity = CatalogIdentity {
            provider: entry.provider,
            auth: auth_mode,
            endpoint: entry.endpoint.trim_end_matches('/').to_owned(),
            api_key_env: if matches!(entry.provider, ProviderKind::ChatCompletions)
                && auth_mode == RouteAuth::ApiKey
                && entry.credential_ref.is_none()
            {
                entry.api_key_env.clone()
            } else {
                None
            },
            credential: if oauth_provider.is_some() || entry.credential_ref.is_some() {
                credential_ref.clone()
            } else {
                None
            },
        };
        let effort = entry.effort.clone().filter(|effort| {
            if !cached_models
                .iter()
                .any(|(identity, _)| identity == &catalog_identity)
            {
                cached_models.push((
                    catalog_identity.clone(),
                    complete_cached_models(data_dir, &catalog_identity),
                ));
            }
            hull_providers::adapters::valid_effort(effort)
                && cached_models
                    .iter()
                    .find(|(identity, _)| identity == &catalog_identity)
                    .and_then(|(_, models)| models.as_ref())
                    .is_none_or(|models| {
                        models
                            .iter()
                            .find(|model| model.id == entry.model)
                            .is_some_and(|model| model.supported_efforts.contains(effort))
                    })
        });
        catalog_identities.push((route_id.clone(), catalog_identity));
        let route = Route::new(
            route_id.clone(),
            provider_id.clone(),
            entry.endpoint.clone(),
            entry.model.clone(),
            credential_ref,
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
            credential_route: entry.credential_route.as_deref().map(RouteId::from),
            model: entry.model.clone(),
            enabled: entry.enabled,
            provider_name: match entry.provider {
                ProviderKind::Openai => "OpenAI",
                ProviderKind::Anthropic => "Anthropic",
                ProviderKind::Openrouter => "OpenRouter",
                ProviderKind::ChatCompletions => "OpenAI-compatible",
            },
            oauth_provider,
            allows_keyless: matches!(entry.provider, ProviderKind::ChatCompletions)
                && entry.api_key_env.is_none(),
            has_credential_metadata,
            supports_effort: entry.provider.supports_effort(),
        });
        providers.push(ProviderRegistration {
            id: provider_id,
            name: entry.provider_id,
            adapter,
        });
        request_defaults.push((
            route_id,
            ProviderRequestDefaults {
                effort,
                max_output_tokens: entry.max_output_tokens,
            },
        ));
        routes.push(route);
    }
    Ok(HostProviderRoutes {
        catalog_identities,
        routes,
        providers,
        default_route: Some(RouteId::from(file.default_route.as_str())),
        request_defaults,
        route_summaries,
        seat_preference,
    })
}

/// Older Hull copied its timeouts into every route it wrote, and seeded sign-in routes with an
/// 8192-token output cap no one chose. Removes those copies so a route keeps only values someone
/// set; the defaults live in `hull_providers`.
fn drop_copied_defaults(data_dir: &Path) -> Result<(), HostProviderConfigError> {
    let path = host_provider_routes_path(data_dir);
    // A missing file has nothing to clean, and a read-only one is the user's to keep.
    match fs::symlink_metadata(&path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Ok(metadata) if metadata.permissions().readonly() => return Ok(()),
        _ => {}
    }
    let mut editor = RouteEditor::open(data_dir)?;
    let mut changed = false;
    for route in editor
        .routes_mut()?
        .iter_mut()
        .filter_map(serde_json::Value::as_object_mut)
    {
        let sign_in = route
            .get("auth")
            .and_then(serde_json::Value::as_str)
            .is_some_and(|auth| auth != "api_key");
        let copied = [
            (
                "connect_timeout_seconds",
                Some(DEFAULT_CONNECT_TIMEOUT_SECONDS),
            ),
            (
                "stream_idle_timeout_seconds",
                Some(DEFAULT_STREAM_IDLE_TIMEOUT_SECONDS),
            ),
            ("max_output_tokens", sign_in.then_some(8192)),
        ];
        for (field, value) in copied {
            if value.is_some() && route.get(field).and_then(serde_json::Value::as_u64) == value {
                route.remove(field);
                changed = true;
            }
        }
    }
    if changed {
        editor.save()?;
    }
    Ok(())
}

/// Lists route profiles explicitly configured for provider-owned OAuth.
///
/// This reads only route metadata and is safe to call before opening the Runtime.
///
/// # Errors
/// Returns an error when the file is unreadable or route entries are invalid. A stale default
/// selection does not prevent profile lookup.
pub fn configured_oauth_profiles(
    data_dir: &Path,
) -> Result<Vec<OAuthRouteProfile>, HostProviderConfigError> {
    let Some((file, _)) = read_routes(&host_provider_routes_path(data_dir))? else {
        return Ok(Vec::new());
    };
    Ok(file
        .routes
        .into_iter()
        .filter(|route| route.credential_route.is_none())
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

pub(crate) fn read_host_provider_route_file(
    data_dir: &Path,
) -> Result<Option<RouteFile>, HostProviderConfigError> {
    Ok(read_routes(&host_provider_routes_path(data_dir))?.map(|(file, _)| file))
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
    let mut editor = RouteEditor::open(data_dir)?;
    if !editor
        .routes_mut()?
        .iter()
        .any(|route| route["id"].as_str() == Some(route_id.as_str()))
    {
        return Err(HostProviderConfigError::Invalid);
    }
    editor.document["default_route"] = route_id.as_str().into();
    editor.save()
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
