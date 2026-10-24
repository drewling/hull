//! Host-owned provider route configuration loaded from the private Runtime data directory.

use hull_core::{ContentHash, ProjectRelativePath, SourceRevision};
use hull_providers::{
    Capability, CredentialRef, DisclosureCategory, ProviderEffort, ProviderId, Route,
    RouteCapabilities, RouteId,
    adapters::{AnthropicAdapter, OpenAiAdapter},
};
use serde::Deserialize;
use std::{
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
    sync::Arc,
};
use thiserror::Error;

use crate::ProviderRegistration;

const CONFIG_FILE: &str = "provider-routes.json";
const MAX_ROUTES: usize = 32;
const CONFIG_SOURCE: &str = "hull-cli/provider-routes.json";

/// Configured host provider routes, adapters, and their default selection.
///
/// Credential values are never stored in this configuration. The adapters resolve their
/// provider-specific API key from the normal credential source when a request is made.
pub struct HostProviderRoutes {
    pub routes: Vec<Route>,
    pub providers: Vec<ProviderRegistration>,
    pub default_route: Option<RouteId>,
    pub route_source: Option<SourceRevision>,
    pub request_defaults: Vec<(RouteId, ProviderRequestDefaults)>,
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
    #[error("provider route configuration could not be fingerprinted")]
    Fingerprint,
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
    effort: Option<ProviderEffort>,
    max_output_tokens: Option<u32>,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
enum ProviderKind {
    Openai,
    Anthropic,
}

/// Loads provider routes from `provider-routes.json` in `data_dir`.
///
/// The file format is `{"default_route":"route-id","routes":[{"id":"route-id",
/// "provider_id":"openai-primary","provider":"openai","endpoint":
/// "https://api.openai.com/v1","model":"model-name"}]}`. API keys remain in the provider's
/// credential source, not in this file. A missing file means routes are not yet configured.
///
/// # Errors
/// Returns an error for unreadable or invalid configuration. Error text intentionally omits
/// values from the file.
pub fn load_host_provider_routes(
    data_dir: &Path,
) -> Result<HostProviderRoutes, HostProviderConfigError> {
    let path = data_dir.join(CONFIG_FILE);
    let contents = match fs::read(&path) {
        Ok(contents) => contents,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(HostProviderRoutes {
                routes: Vec::new(),
                providers: Vec::new(),
                default_route: None,
                route_source: None,
                request_defaults: Vec::new(),
            });
        }
        Err(error) => return Err(HostProviderConfigError::Read(error)),
    };
    let file: RouteFile =
        serde_json::from_slice(&contents).map_err(|_| HostProviderConfigError::Invalid)?;
    if file.routes.is_empty() || file.routes.len() > MAX_ROUTES {
        return Err(HostProviderConfigError::Invalid);
    }

    let mut routes = Vec::with_capacity(file.routes.len());
    let mut providers = Vec::with_capacity(file.routes.len());
    let mut request_defaults = Vec::with_capacity(file.routes.len());
    let mut route_ids = HashSet::new();
    let mut provider_ids = HashSet::new();
    let mut has_default = false;
    for entry in file.routes {
        if !valid_token(&entry.id)
            || !valid_token(&entry.provider_id)
            || !valid_token(&entry.model)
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
        let route = Route::new(
            route_id.clone(),
            provider_id.clone(),
            entry.endpoint.clone(),
            entry.model,
            Some(CredentialRef::from(entry.provider_id.as_str())),
            RouteCapabilities {
                required: [Capability::Streaming].into_iter().collect(),
                available: [Capability::Streaming, Capability::ToolCalls]
                    .into_iter()
                    .collect(),
            },
            [DisclosureCategory::Project].into_iter().collect(),
        );
        let adapter: Arc<dyn hull_providers::Provider> = match entry.provider {
            ProviderKind::Openai => {
                Arc::new(OpenAiAdapter::from_env(provider_id.clone(), entry.endpoint))
            }
            ProviderKind::Anthropic => Arc::new(AnthropicAdapter::from_env(
                provider_id.clone(),
                entry.endpoint,
            )),
        };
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
    })
}

fn valid_token(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
}

fn valid_endpoint(value: &str) -> bool {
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

/// Returns the standard configuration file path for host route setup and diagnostics.
#[must_use]
pub fn host_provider_routes_path(data_dir: &Path) -> PathBuf {
    data_dir.join(CONFIG_FILE)
}

#[cfg(test)]
mod tests {
    use super::{HostProviderConfigError, host_provider_routes_path, load_host_provider_routes};
    use hull_providers::ProviderEffort;
    use std::fs;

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
        assert_eq!(
            routes.request_defaults[0].1.effort,
            Some(ProviderEffort::Low)
        );
        assert_eq!(routes.request_defaults[0].1.max_output_tokens, Some(128));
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
}
