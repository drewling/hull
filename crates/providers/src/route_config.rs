use crate::ProviderEffort;
use serde::Deserialize;
use std::{
    collections::{HashMap, HashSet},
    time::{Duration, Instant},
};
use url::Url;

pub const DEFAULT_CONNECT_TIMEOUT_SECONDS: u64 = 10;
/// How long a stream may send nothing before it is retried, for providers whose silences are not
/// measured. Older Hull also copied this into route files.
pub const DEFAULT_STREAM_IDLE_TIMEOUT_SECONDS: u64 = 600;
/// The same for OpenAI and Anthropic. No successful call in run history was silent this long:
/// the longest short reply took 238 s from Anthropic and 98 s from OpenAI.
pub(crate) const MEASURED_STREAM_IDLE_TIMEOUT_SECONDS: u64 = 300;
pub const DEFAULT_OPENAI_API_ENDPOINT: &str = "https://api.openai.com/v1";
pub const DEFAULT_ANTHROPIC_API_ENDPOINT: &str = "https://api.anthropic.com";
pub const DEFAULT_OPENROUTER_API_ENDPOINT: &str = "https://openrouter.ai/api/v1";

#[derive(Deserialize)]
pub struct RouteFile {
    /// An older Hull's default model. Reading moves that route to the front, so seats that chose
    /// no model still start on it.
    #[serde(default)]
    default_route: Option<String>,
    #[serde(default)]
    pub seat_preference: Option<String>,
    #[serde(default)]
    pub auto_compact_percent: Option<u8>,
    pub routes: Vec<RouteEntry>,
}

impl RouteFile {
    pub fn prepare(&mut self) -> Result<(), crate::ProviderError> {
        self.prepare_inner(false)
    }

    #[cfg(feature = "test-support")]
    pub fn prepare_loopback_fixture(&mut self) -> Result<(), crate::ProviderError> {
        self.prepare_inner(true)
    }

    fn prepare_inner(&mut self, allow_loopback: bool) -> Result<(), crate::ProviderError> {
        for route in &mut self.routes {
            route.apply_preset()?;
        }
        let default = self.default_route.as_deref();
        if let Some(index) = default.and_then(|id| self.routes.iter().position(|r| r.id == id)) {
            self.routes[..=index].rotate_right(1);
        }
        self.validate(allow_loopback)
    }

    fn validate(&self, allow_loopback: bool) -> Result<(), crate::ProviderError> {
        if self.routes.is_empty() {
            return Err(crate::ProviderError::InvalidRequest);
        }
        if self
            .auto_compact_percent
            .is_some_and(|percent| !(1..=100).contains(&percent))
        {
            return Err(crate::ProviderError::InvalidRequest);
        }

        let mut route_ids = HashSet::new();
        let mut provider_ids = HashSet::new();
        let mut credential_refs: HashMap<&str, Vec<&RouteEntry>> = HashMap::new();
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
                return Err(crate::ProviderError::InvalidRequest);
            }
            configured_connect_timeout(route.connect_timeout_seconds)?;
            route.stream_idle_timeout()?;

            let auth = route.auth.unwrap_or(RouteAuth::ApiKey);
            let credential_ref_valid = match (route.credential_ref.as_deref(), auth) {
                (None, _) => true,
                (Some(reference), RouteAuth::ApiKey) => {
                    if valid_token(reference) {
                        credential_refs.entry(reference).or_default().push(route);
                        true
                    } else {
                        false
                    }
                }
                (Some(_), _) => false,
            };
            if !credential_ref_valid {
                return Err(crate::ProviderError::InvalidRequest);
            }
            let endpoint_matches = match (route.provider, auth) {
                (
                    ProviderKind::Openai | ProviderKind::Anthropic | ProviderKind::ChatCompletions,
                    RouteAuth::ApiKey,
                ) => true,
                (ProviderKind::Openrouter, RouteAuth::ApiKey) => {
                    is_openrouter_endpoint(&route.endpoint, allow_loopback)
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
                return Err(crate::ProviderError::InvalidRequest);
            }
        }

        self.validate_shared_credential_references(&credential_refs)?;
        self.validate_credential_routes()?;
        Ok(())
    }

    fn validate_shared_credential_references(
        &self,
        groups: &HashMap<&str, Vec<&RouteEntry>>,
    ) -> Result<(), crate::ProviderError> {
        for routes in groups.values().filter(|routes| routes.len() > 1) {
            let mut sources = routes
                .iter()
                .copied()
                .filter(|route| route.credential_route.is_none());
            let Some(source) = sources.next() else {
                return Err(crate::ProviderError::InvalidRequest);
            };
            if sources.next().is_some()
                || routes.iter().any(|route| {
                    route.id != source.id
                        && route.credential_route.as_deref() != Some(source.id.as_str())
                })
            {
                return Err(crate::ProviderError::InvalidRequest);
            }
        }
        Ok(())
    }

    fn validate_credential_routes(&self) -> Result<(), crate::ProviderError> {
        for route in &self.routes {
            if let Some(credential_route) = &route.credential_route {
                let Some(source) = self
                    .routes
                    .iter()
                    .find(|source| &source.id == credential_route)
                else {
                    return Err(crate::ProviderError::InvalidRequest);
                };
                if source.id == route.id
                    || source.credential_route.is_some()
                    || source.provider != route.provider
                    || source.endpoint != route.endpoint
                    || source.api_key_env != route.api_key_env
                    || source.credential_ref != route.credential_ref
                    || source.auth.unwrap_or(RouteAuth::ApiKey)
                        != route.auth.unwrap_or(RouteAuth::ApiKey)
                {
                    return Err(crate::ProviderError::InvalidRequest);
                }
            }
        }
        Ok(())
    }
}

#[derive(Deserialize)]
pub struct RouteEntry {
    pub id: String,
    pub provider_id: String,
    /// Opaque credential file account reference for user-managed API keys.
    #[serde(default)]
    pub credential_ref: Option<String>,
    /// Shares the credential profile of another route with the same provider and auth kind.
    #[serde(default)]
    pub credential_route: Option<String>,
    pub provider: ProviderKind,
    #[serde(default)]
    pub endpoint: String,
    pub model: String,
    /// Disabled models remain addressable by existing seat selections.
    #[serde(default = "default_enabled")]
    pub enabled: bool,
    /// A `chat_completions` route may name a preset that fills `endpoint` and `api_key_env`.
    preset: Option<String>,
    /// Environment variable holding a `chat_completions` route's key; none means no key.
    pub api_key_env: Option<String>,
    pub auth: Option<RouteAuth>,
    pub effort: Option<ProviderEffort>,
    pub max_output_tokens: Option<u32>,
    #[serde(default = "default_connect_timeout_seconds")]
    pub connect_timeout_seconds: u64,
    /// Omitted takes the provider's default; `null` turns the limit off.
    #[serde(default, deserialize_with = "explicit")]
    stream_idle_timeout_seconds: Option<Option<u64>>,
}

impl RouteEntry {
    pub(super) fn stream_idle_timeout(&self) -> Result<Option<Duration>, crate::ProviderError> {
        let default = match self.provider {
            ProviderKind::Openai | ProviderKind::Anthropic => MEASURED_STREAM_IDLE_TIMEOUT_SECONDS,
            ProviderKind::Openrouter | ProviderKind::ChatCompletions => {
                DEFAULT_STREAM_IDLE_TIMEOUT_SECONDS
            }
        };
        configured_stream_idle_timeout(self.stream_idle_timeout_seconds.unwrap_or(Some(default)))
    }

    fn apply_preset(&mut self) -> Result<(), crate::ProviderError> {
        let Some(name) = &self.preset else {
            return Ok(());
        };
        let preset = crate::adapters::PRESETS
            .iter()
            .find(|preset| preset.name == name)
            .filter(|_| matches!(self.provider, ProviderKind::ChatCompletions))
            .ok_or(crate::ProviderError::InvalidRequest)?;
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

fn default_enabled() -> bool {
    true
}

fn default_connect_timeout_seconds() -> u64 {
    DEFAULT_CONNECT_TIMEOUT_SECONDS
}

pub(super) fn configured_connect_timeout(seconds: u64) -> Result<Duration, crate::ProviderError> {
    if seconds == 0 {
        return Err(crate::ProviderError::InvalidRequest);
    }
    let timeout = Duration::from_secs(seconds);
    if Instant::now().checked_add(timeout).is_none() {
        return Err(crate::ProviderError::InvalidRequest);
    }
    Ok(timeout)
}

/// Keeps a written `null` apart from an omitted field.
fn explicit<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Option<u64>>, D::Error> {
    Option::<u64>::deserialize(deserializer).map(Some)
}

pub(super) fn configured_stream_idle_timeout(
    seconds: Option<u64>,
) -> Result<Option<Duration>, crate::ProviderError> {
    let Some(seconds) = seconds else {
        return Ok(None);
    };
    if seconds == 0 {
        return Err(crate::ProviderError::InvalidRequest);
    }
    let timeout = Duration::from_secs(seconds);
    if Instant::now().checked_add(timeout).is_none() {
        return Err(crate::ProviderError::InvalidRequest);
    }
    Ok(Some(timeout))
}

#[derive(Clone, Copy, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum RouteAuth {
    ApiKey,
    OpenaiSiwc,
    AnthropicSubscriptionOauth,
}

#[derive(Clone, Copy, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum ProviderKind {
    Openai,
    Anthropic,
    Openrouter,
    ChatCompletions,
}

impl ProviderKind {
    /// Whether this adapter sends a provider effort parameter.
    #[must_use]
    pub const fn supports_effort(self) -> bool {
        matches!(self, Self::Openai | Self::Anthropic)
    }
}

fn valid_token(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
}

fn valid_model_id(provider: ProviderKind, value: &str) -> bool {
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

fn is_openrouter_endpoint(value: &str, allow_loopback: bool) -> bool {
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
    allow_loopback
        && endpoint.scheme() == "http"
        && matches!(endpoint.host_str(), Some("localhost" | "127.0.0.1"))
        && endpoint.port().is_some()
        && path == "/v1"
}

/// Whether the endpoint is on this Mac, so reaching it needs no network.
#[must_use]
pub fn loopback_endpoint(value: &str) -> bool {
    Url::parse(value).is_ok_and(|endpoint| match endpoint.host() {
        Some(url::Host::Domain(domain)) => domain == "localhost",
        Some(url::Host::Ipv4(address)) => address.is_loopback(),
        Some(url::Host::Ipv6(address)) => address.is_loopback(),
        None => false,
    })
}

pub fn valid_endpoint(value: &str) -> bool {
    if value.len() > 2048
        || value
            .bytes()
            .any(|byte| byte.is_ascii_whitespace() || byte.is_ascii_control())
    {
        return false;
    }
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
    match endpoint.scheme() {
        "https" => endpoint.host_str().is_some(),
        "http" => {
            matches!(endpoint.host_str(), Some("localhost" | "127.0.0.1"))
                && has_explicit_nonzero_port(value)
        }
        _ => false,
    }
}

fn has_explicit_nonzero_port(value: &str) -> bool {
    let Some((_, remainder)) = value.split_once("://") else {
        return false;
    };
    let authority = remainder.split('/').next().unwrap_or_default();
    let Some((_, port)) = authority.rsplit_once(':') else {
        return false;
    };
    port.parse::<u16>().is_ok_and(|port| port != 0)
}

fn is_openai_endpoint(value: &str) -> bool {
    value.trim_end_matches('/') == DEFAULT_OPENAI_API_ENDPOINT
}

fn is_anthropic_endpoint(value: &str) -> bool {
    value.trim_end_matches('/') == DEFAULT_ANTHROPIC_API_ENDPOINT
}

#[cfg(test)]
mod tests;
