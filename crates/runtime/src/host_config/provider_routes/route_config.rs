use hull_providers::ProviderEffort;
use serde::Deserialize;
use std::{
    collections::HashSet,
    fs,
    io::Read,
    path::Path,
    time::{Duration, Instant},
};
use url::Url;

use super::HostProviderConfigError;

pub(super) const MAX_CONFIG_BYTES: usize = 1_048_576;
const DEFAULT_CONNECT_TIMEOUT_SECONDS: u64 = 10;
const DEFAULT_STREAM_IDLE_TIMEOUT_SECONDS: u64 = 600;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct RouteFile {
    pub(super) default_route: String,
    pub(super) routes: Vec<RouteEntry>,
}

impl RouteFile {
    pub(super) fn read(path: &Path) -> Result<Option<(Self, Vec<u8>)>, HostProviderConfigError> {
        let contents = match read_route_config(path) {
            Ok(contents) => contents,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(HostProviderConfigError::Read(error)),
        };
        let mut file: Self =
            serde_json::from_slice(&contents).map_err(HostProviderConfigError::InvalidJson)?;
        for route in &mut file.routes {
            route.apply_preset()?;
        }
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
                || !valid_key_env(route)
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
                (
                    ProviderKind::Openai | ProviderKind::Anthropic | ProviderKind::ChatCompletions,
                    RouteAuth::ApiKey,
                ) => true,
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
pub(super) struct RouteEntry {
    pub(super) id: String,
    pub(super) provider_id: String,
    pub(super) provider: ProviderKind,
    #[serde(default)]
    pub(super) endpoint: String,
    pub(super) model: String,
    /// A `chat_completions` route may name a preset that fills `endpoint` and `api_key_env`.
    preset: Option<String>,
    /// Environment variable holding a `chat_completions` route's key; none means no key.
    pub(super) api_key_env: Option<String>,
    pub(super) auth: Option<RouteAuth>,
    pub(super) effort: Option<ProviderEffort>,
    pub(super) max_output_tokens: Option<u32>,
    #[serde(default = "default_connect_timeout_seconds")]
    pub(super) connect_timeout_seconds: u64,
    #[serde(default = "default_stream_idle_timeout_seconds")]
    pub(super) stream_idle_timeout_seconds: Option<u64>,
}

impl RouteEntry {
    fn apply_preset(&mut self) -> Result<(), HostProviderConfigError> {
        let Some(name) = &self.preset else {
            return Ok(());
        };
        let preset = hull_providers::adapters::PRESETS
            .iter()
            .find(|preset| preset.name == name)
            .filter(|_| matches!(self.provider, ProviderKind::ChatCompletions))
            .ok_or(HostProviderConfigError::Invalid)?;
        if self.endpoint.is_empty() {
            preset.base_url.clone_into(&mut self.endpoint);
        }
        if self.api_key_env.is_none() {
            self.api_key_env = preset.key_env.map(str::to_owned);
        }
        Ok(())
    }
}

fn valid_key_env(route: &RouteEntry) -> bool {
    route.api_key_env.as_deref().is_none_or(|name| {
        matches!(route.provider, ProviderKind::ChatCompletions)
            && !name.is_empty()
            && name.len() <= 128
            && name
                .bytes()
                .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit() || byte == b'_')
    })
}

fn default_connect_timeout_seconds() -> u64 {
    DEFAULT_CONNECT_TIMEOUT_SECONDS
}

pub(super) fn configured_connect_timeout(
    seconds: u64,
) -> Result<Duration, HostProviderConfigError> {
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

pub(super) fn configured_stream_idle_timeout(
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
pub(super) enum RouteAuth {
    ApiKey,
    OpenaiSiwc,
    AnthropicSubscriptionOauth,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum ProviderKind {
    Openai,
    Anthropic,
    Openrouter,
    ChatCompletions,
}

pub(super) fn read_route_config(path: &Path) -> Result<Vec<u8>, std::io::Error> {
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

pub(super) fn valid_model_id(provider: ProviderKind, value: &str) -> bool {
    if matches!(provider, ProviderKind::ChatCompletions) {
        // Local and hosted servers name models freely, such as `llama3.2:latest`.
        return !value.is_empty()
            && value.len() <= 128
            && value.bytes().all(|byte| {
                byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'/' | b':')
            });
    }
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
