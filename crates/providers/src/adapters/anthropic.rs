use super::{
    AnthropicOAuthSessionManager, AuthError, CredentialSource,
    anthropic_oauth::{API_BASE_URL, HULL_USER_AGENT},
    shared::{tool_result_text, wire_tool_name, wire_tool_names},
};
use crate::{
    Capability, CapabilityAvailability, Provider, ProviderError, ProviderErrorClass,
    ProviderFuture, ProviderId, ProviderRequest, ProviderSearchResult, ProviderStream,
    RateLimitWindowKind, Route, SafeProviderHttpErrorMessage,
};
use hull_core::{ContentBlock, Role, ToolOutcome};
use reqwest::Client;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap},
    sync::Arc,
    time::{Duration, SystemTime},
};
use tokio_util::sync::CancellationToken;

mod stream;
use stream::AnthropicStreamState;

/// Anthropic Messages API adapter using HTTP and server-sent events.
///
/// HTTP client initialization failures are returned as transient provider errors when an
/// operation is attempted, rather than panicking during adapter construction.
pub struct AnthropicAdapter {
    client: Result<Client, ProviderError>,
    provider_id: ProviderId,
    base_url: String,
    credentials: AnthropicCredentials,
}

#[derive(Clone)]
enum AnthropicCredentials {
    ApiKey(Arc<dyn CredentialSource>),
    Subscription(Arc<AnthropicOAuthSessionManager>),
}

const DEFAULT_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const DEFAULT_IDLE_TIMEOUT: Duration = Duration::from_secs(600);
pub(super) const MAX_DIAGNOSTIC_EVENT_TYPES: usize = 12;
const DEFAULT_CANONICAL_MAX_OUTPUT_TOKENS: u32 = 16_384;
const OAUTH_BETA_HEADERS: &str = "claude-code-20250219,oauth-2025-04-20";
const CLAUDE_AGENT_SDK_SYSTEM_IDENTITY: &str =
    "You are a Claude agent, built on Anthropic's Claude Agent SDK.";

impl AnthropicAdapter {
    /// Creates an adapter with an injected credential source and a transport base URL.
    ///
    /// If the HTTP client cannot be initialized, provider operations return a transient error.
    #[must_use]
    pub fn new(
        provider_id: ProviderId,
        base_url: impl Into<String>,
        credentials: Arc<dyn CredentialSource>,
    ) -> Self {
        Self::with_optional_oauth_timeouts(
            provider_id,
            base_url,
            AnthropicCredentials::ApiKey(credentials),
            DEFAULT_CONNECT_TIMEOUT,
            Some(DEFAULT_IDLE_TIMEOUT),
        )
    }

    /// Creates an API-key adapter with configured connection and optional read-idle timeouts.
    #[must_use]
    pub fn new_with_timeouts(
        provider_id: ProviderId,
        base_url: impl Into<String>,
        credentials: Arc<dyn CredentialSource>,
        connect_timeout: Duration,
        idle_timeout: Option<Duration>,
    ) -> Self {
        Self::with_optional_oauth_timeouts(
            provider_id,
            base_url,
            AnthropicCredentials::ApiKey(credentials),
            connect_timeout,
            idle_timeout,
        )
    }

    fn with_optional_oauth_timeouts(
        provider_id: ProviderId,
        base_url: impl Into<String>,
        credentials: AnthropicCredentials,
        connect_timeout: Duration,
        idle_timeout: Option<Duration>,
    ) -> Self {
        let mut builder = Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .user_agent(HULL_USER_AGENT)
            .connect_timeout(connect_timeout);
        if let Some(idle_timeout) = idle_timeout {
            builder = builder.read_timeout(idle_timeout);
        }
        Self {
            // Client construction can fail while initializing the TLS backend. Keep adapter
            // creation infallible, then report the redacted failure from provider operations.
            client: builder
                .build()
                .map_err(|error| ProviderError::with_source(ProviderErrorClass::Transient, error)),
            provider_id,
            base_url: base_url.into().trim_end_matches('/').to_owned(),
            credentials,
        }
    }

    /// Creates a subscription OAuth adapter with configured connection and optional read-idle timeouts.
    #[must_use]
    pub fn with_subscription_oauth_and_timeouts(
        provider_id: ProviderId,
        sessions: Arc<AnthropicOAuthSessionManager>,
        connect_timeout: Duration,
        idle_timeout: Option<Duration>,
    ) -> Self {
        Self::with_optional_oauth_timeouts(
            provider_id,
            API_BASE_URL,
            AnthropicCredentials::Subscription(sessions),
            connect_timeout,
            idle_timeout,
        )
    }

    #[cfg(test)]
    pub(super) fn with_subscription_oauth_base_url(
        provider_id: ProviderId,
        base_url: impl Into<String>,
        sessions: Arc<AnthropicOAuthSessionManager>,
    ) -> Self {
        Self::with_optional_oauth_timeouts(
            provider_id,
            base_url,
            AnthropicCredentials::Subscription(sessions),
            DEFAULT_CONNECT_TIMEOUT,
            Some(DEFAULT_IDLE_TIMEOUT),
        )
    }

    fn messages_url(base_url: &str, oauth: bool) -> String {
        let base_url = base_url.trim_end_matches('/');
        let url = if base_url.ends_with("/v1") {
            format!("{base_url}/messages")
        } else {
            format!("{base_url}/v1/messages")
        };
        if oauth {
            format!("{url}?beta=true")
        } else {
            url
        }
    }

    fn count_tokens_url(base_url: &str, oauth: bool) -> String {
        let base_url = base_url.trim_end_matches('/');
        let url = if base_url.ends_with("/v1") {
            format!("{base_url}/messages/count_tokens")
        } else {
            format!("{base_url}/v1/messages/count_tokens")
        };
        if oauth {
            format!("{url}?beta=true")
        } else {
            url
        }
    }
}

impl Provider for AnthropicAdapter {
    fn capabilities(&self, _route: &crate::Route) -> CapabilityAvailability {
        [Capability::Streaming, Capability::ToolCalls]
            .into_iter()
            .collect()
    }

    fn native_web_search_provider(&self, route: &Route) -> Option<&'static str> {
        (route.provider == self.provider_id
            && route.endpoint().trim_end_matches('/') == self.base_url
            && self.base_url == API_BASE_URL.trim_end_matches('/')
            && matches!(
                route.model.as_str(),
                "claude-haiku-5-5" | "claude-sonnet-5-5" | "claude-opus-5-5"
            )
            && route.credential.is_some())
        .then_some("anthropic")
    }

    fn native_web_search(
        &self,
        route: &Route,
        query: &str,
        max_results: usize,
        cancellation: CancellationToken,
    ) -> ProviderFuture<'_, Result<Vec<ProviderSearchResult>, ProviderError>> {
        let client = self.client.clone();
        let provider_id = self.provider_id.clone();
        let base_url = self.base_url.clone();
        let credentials = self.credentials.clone();
        let route = route.clone();
        let query = query.to_owned();
        Box::pin(async move {
            if cancellation.is_cancelled() {
                return Err(ProviderError::Cancelled);
            }
            if route.provider != provider_id
                || route.endpoint().trim_end_matches('/') != base_url
                || base_url != API_BASE_URL.trim_end_matches('/')
                || !matches!(
                    route.model.as_str(),
                    "claude-haiku-5-5" | "claude-sonnet-5-5" | "claude-opus-5-5"
                )
                || !(1..=20).contains(&max_results)
                || query.trim().is_empty()
                || query.len() > 512
            {
                return Err(ProviderError::UnsupportedCapability);
            }
            let client = client?;
            let credential_ref = route
                .credential
                .as_ref()
                .ok_or(ProviderError::Authentication)?;
            let (secret, oauth) = match credentials {
                AnthropicCredentials::ApiKey(source) => (
                    source
                        .resolve(credential_ref)
                        .map_err(AuthError::into_provider_error)?,
                    false,
                ),
                AnthropicCredentials::Subscription(sessions) => (
                    sessions
                        .valid_access_token(credential_ref)
                        .await
                        .map_err(|source| {
                            let class = if source.is_keychain_denied() {
                                ProviderErrorClass::KeychainAccessDenied
                            } else {
                                ProviderErrorClass::Authentication
                            };
                            ProviderError::with_source(class, source)
                        })?,
                    true,
                ),
            };
            let mut body = json!({
                "model": route.model,
                "max_tokens": 256,
                "messages": [{"role": "user", "content": format!("Search the web once for sources matching this query. For each source, return its short cited text as a snippet, without a general answer: {query}")}],
                "tools": [{
                    "type": "web_search_20250305",
                    "name": "web_search",
                    "max_uses": 1,
                    "allowed_callers": ["direct"]
                }],
                "tool_choice": {"type": "tool", "name": "web_search"}
            });
            if oauth {
                body["system"] = json!([{"type":"text", "text": CLAUDE_AGENT_SDK_SYSTEM_IDENTITY}]);
            }
            let request = client
                .post(Self::messages_url(&base_url, oauth))
                .header("anthropic-version", "2023-06-01")
                .header("content-type", "application/json");
            let request = if oauth {
                request
                    .header("authorization", format!("Bearer {}", secret.expose()))
                    .header("anthropic-beta", OAUTH_BETA_HEADERS)
            } else {
                request.header("x-api-key", secret.expose())
            };
            let response =
                super::shared::send_cancellable(request.json(&body), &cancellation).await?;
            let response =
                super::shared::checked_response(response, &cancellation, |status, source, body| {
                    ProviderError::HttpResponse {
                        status,
                        error_type: anthropic_error_type(body),
                        message: anthropic_error_message(body),
                        source: Box::new(source),
                    }
                })
                .await?;
            let value = super::shared::response_json_bounded(response, &cancellation).await?;
            Ok(parse_anthropic_native_results(&value, max_results))
        })
    }

    fn oauth_rate_limit_window_kinds(
        &self,
        route: &crate::Route,
    ) -> Option<Vec<RateLimitWindowKind>> {
        matches!(&self.credentials, AnthropicCredentials::Subscription(_))
            .then_some(
                [
                    RateLimitWindowKind::Requests,
                    RateLimitWindowKind::Tokens,
                    RateLimitWindowKind::InputTokens,
                    RateLimitWindowKind::OutputTokens,
                ]
                .into(),
            )
            .filter(|_| {
                route.provider == self.provider_id
                    && route.endpoint().trim_end_matches('/') == self.base_url
                    && route.credential.is_some()
            })
    }

    fn count_input_tokens(
        &self,
        request: ProviderRequest,
        cancellation: CancellationToken,
    ) -> ProviderFuture<'_, Result<u32, ProviderError>> {
        let client = self.client.clone();
        let provider_id = self.provider_id.clone();
        let base_url = self.base_url.clone();
        let credentials = self.credentials.clone();

        Box::pin(async move {
            if cancellation.is_cancelled() {
                return Err(ProviderError::Cancelled);
            }
            let route = request.route();
            if route.provider != provider_id || route.endpoint().trim_end_matches('/') != base_url {
                return Err(ProviderError::UnsupportedCapability);
            }
            let client = client?;
            let credential_ref = route
                .credential
                .as_ref()
                .ok_or(ProviderError::Authentication)?;
            let (secret, oauth) = match credentials {
                AnthropicCredentials::ApiKey(source) => (
                    source
                        .resolve(credential_ref)
                        .map_err(AuthError::into_provider_error)?,
                    false,
                ),
                AnthropicCredentials::Subscription(sessions) => (
                    sessions
                        .valid_access_token(credential_ref)
                        .await
                        .map_err(|source| {
                            let class = if source.is_keychain_denied() {
                                ProviderErrorClass::KeychainAccessDenied
                            } else {
                                ProviderErrorClass::Authentication
                            };
                            ProviderError::with_source(class, source)
                        })?,
                    true,
                ),
            };
            let mut body = request_body(&request)?;
            {
                let body = body.as_object_mut().ok_or(ProviderError::InvalidRequest)?;
                body.remove("max_tokens");
                body.remove("stream");
                if oauth {
                    body.entry("system")
                        .and_modify(|system| {
                            if let Some(system) = system.as_array_mut() {
                                system.insert(
                                    0,
                                    json!({"type":"text", "text":CLAUDE_AGENT_SDK_SYSTEM_IDENTITY}),
                                );
                            }
                        })
                        .or_insert_with(
                            || json!([{"type":"text", "text":CLAUDE_AGENT_SDK_SYSTEM_IDENTITY}]),
                        );
                }
            }

            let request = client
                .post(Self::count_tokens_url(&base_url, oauth))
                .header("anthropic-version", "2023-06-01")
                .header("content-type", "application/json");
            let request = if oauth {
                request
                    .header("authorization", format!("Bearer {}", secret.expose()))
                    .header("anthropic-beta", OAUTH_BETA_HEADERS)
            } else {
                request.header("x-api-key", secret.expose())
            };
            let response =
                super::shared::send_cancellable(request.json(&body), &cancellation).await?;
            let response =
                super::shared::checked_response(response, &cancellation, |status, source, body| {
                    ProviderError::HttpResponse {
                        status,
                        error_type: anthropic_error_type(body),
                        message: anthropic_error_message(body),
                        source: Box::new(source),
                    }
                })
                .await?;
            let value = super::shared::response_json_bounded(response, &cancellation).await?;
            let tokens = value
                .get("input_tokens")
                .and_then(Value::as_u64)
                .ok_or(ProviderError::Protocol)?;
            u32::try_from(tokens).map_err(|_| ProviderError::Protocol)
        })
    }

    fn stream(
        &self,
        request: ProviderRequest,
        cancellation: CancellationToken,
    ) -> ProviderFuture<'_, Result<ProviderStream, ProviderError>> {
        let client = self.client.clone();
        let provider_id = self.provider_id.clone();
        let configured_base_url = self.base_url.clone();
        let credentials = self.credentials.clone();

        Box::pin(async move {
            if cancellation.is_cancelled() {
                return Err(ProviderError::Cancelled);
            }
            let route = request.route();
            if route.provider != provider_id
                || route.endpoint().trim_end_matches('/') != configured_base_url
            {
                return Err(ProviderError::InvalidRequest);
            }
            let client = client?;
            let tool_names = wire_tool_names(request.tools())?;
            let credential_ref = request
                .route()
                .credential
                .as_ref()
                .ok_or(ProviderError::Authentication)?;
            let (secret, oauth) = match credentials {
                AnthropicCredentials::ApiKey(source) => (
                    source
                        .resolve(credential_ref)
                        .map_err(AuthError::into_provider_error)?,
                    false,
                ),
                AnthropicCredentials::Subscription(sessions) => (
                    sessions
                        .valid_access_token(credential_ref)
                        .await
                        .map_err(|source| {
                            let class = if source.is_keychain_denied() {
                                ProviderErrorClass::KeychainAccessDenied
                            } else {
                                ProviderErrorClass::Authentication
                            };
                            ProviderError::with_source(class, source)
                        })?,
                    true,
                ),
            };
            let url = Self::messages_url(route.endpoint(), oauth);
            let max_output_tokens = effective_max_output_tokens(&request);
            let mut body = request_body(&request)?;
            if oauth {
                let identity = json!({"type":"text", "text":CLAUDE_AGENT_SDK_SYSTEM_IDENTITY});
                if let Some(system) = body.get_mut("system").and_then(Value::as_array_mut) {
                    system.insert(0, identity);
                } else {
                    body["system"] = json!([identity]);
                }
            }
            let response = {
                let mut send = client
                    .post(url)
                    .header("anthropic-version", "2023-06-01")
                    .header("content-type", "application/json");
                send = if oauth {
                    send.header("authorization", format!("Bearer {}", secret.expose()))
                        .header("anthropic-beta", OAUTH_BETA_HEADERS)
                } else {
                    send.header("x-api-key", secret.expose())
                };
                let request = send.json(&body);
                super::shared::send_cancellable(request, &cancellation).await?
            };
            let response =
                super::shared::checked_response(response, &cancellation, |status, source, body| {
                    ProviderError::HttpResponse {
                        status,
                        error_type: anthropic_error_type(body),
                        message: anthropic_error_message(body),
                        source: Box::new(source),
                    }
                })
                .await?;
            let http_status = response.status().as_u16();
            let rate_limits = if oauth {
                crate::rate_limit::anthropic_windows(response.headers(), SystemTime::now())
            } else {
                Vec::new()
            };
            let state = AnthropicStreamState::new(
                response,
                cancellation,
                tool_names,
                http_status,
                rate_limits,
                max_output_tokens,
            );
            let stream =
                futures_util::stream::unfold(
                    state,
                    |state| async move { state.next_event().await },
                );
            Ok(Box::pin(stream) as ProviderStream)
        })
    }
}

fn parse_anthropic_native_results(value: &Value, max_results: usize) -> Vec<ProviderSearchResult> {
    let cited_snippets = anthropic_cited_snippets(value);
    value
        .get("content")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|block| block.get("type").and_then(Value::as_str) == Some("web_search_tool_result"))
        .flat_map(|block| {
            block
                .get("content")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
        })
        .filter(|result| result.get("type").and_then(Value::as_str) == Some("web_search_result"))
        .filter_map(|result| {
            let (title, url) = (
                result.get("title").and_then(Value::as_str)?,
                result.get("url").and_then(Value::as_str)?,
            );
            let snippet = result
                .get("snippet")
                .or_else(|| result.get("cited_text"))
                .and_then(Value::as_str)
                .or_else(|| cited_snippets.get(url).map(String::as_str))?;
            if snippet.trim().is_empty() {
                return None;
            }
            Some(ProviderSearchResult {
                title: title.to_owned(),
                url: url.to_owned(),
                snippet: snippet.to_owned(),
            })
        })
        .take(max_results)
        .collect()
}

fn anthropic_cited_snippets(value: &Value) -> BTreeMap<String, String> {
    value
        .get("content")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .flat_map(|block| {
            block
                .get("citations")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
        })
        .filter_map(|citation| {
            let url = citation.get("url").and_then(Value::as_str)?;
            let cited_text = citation.get("cited_text").and_then(Value::as_str)?;
            (!cited_text.trim().is_empty()).then(|| (url.to_owned(), cited_text.to_owned()))
        })
        .collect()
}

pub(super) fn request_body(request: &ProviderRequest) -> Result<Value, ProviderError> {
    wire_tool_names(request.tools())?;
    let mut system = Vec::new();
    let mut messages = Vec::new();
    let mut provider_call_ids = HashMap::new();

    for message in request.messages() {
        if message.role() == Role::System {
            for block in message.content() {
                match block {
                    ContentBlock::Text { text } => system.push(json!({"type":"text", "text":text})),
                    ContentBlock::Image { .. } => return Err(ProviderError::UnsupportedCapability),
                    ContentBlock::ToolCall(_) | ContentBlock::ToolResult(_) => {
                        return Err(ProviderError::InvalidRequest);
                    }
                }
            }
            continue;
        }

        let mut content = Vec::new();
        for block in message.content() {
            match block {
                ContentBlock::Text { text } => content.push(json!({"type":"text", "text":text})),
                ContentBlock::Image { .. } => return Err(ProviderError::UnsupportedCapability),
                ContentBlock::ToolCall(call) => {
                    if message.role() != Role::Assistant {
                        return Err(ProviderError::InvalidRequest);
                    }
                    let id = call
                        .provider_call_id()
                        .map(ToString::to_string)
                        .ok_or(ProviderError::InvalidRequest)?;
                    if provider_call_ids.insert(call.id(), id.clone()).is_some() {
                        return Err(ProviderError::InvalidRequest);
                    }
                    content.push(json!({
                        "type":"tool_use",
                        "id":id,
                        "name":wire_tool_name(call.name()),
                        "input":call.arguments(),
                    }));
                }
                ContentBlock::ToolResult(result) => {
                    if message.role() != Role::Tool {
                        return Err(ProviderError::InvalidRequest);
                    }
                    let id = provider_call_ids
                        .get(&result.call_id())
                        .cloned()
                        .ok_or(ProviderError::InvalidRequest)?;
                    content.push(json!({
                        "type":"tool_result",
                        "tool_use_id":id,
                        "content":tool_result_text(result.outcome()),
                        "is_error":!matches!(result.outcome(), ToolOutcome::Success { .. }),
                    }));
                }
            }
        }

        let role = match message.role() {
            Role::Assistant => "assistant",
            Role::User | Role::Tool => "user",
            // System messages are extracted above and continue before this mapping.
            // Keep the defensive error if this loop is changed later.
            Role::System => return Err(ProviderError::Protocol),
        };
        messages.push(json!({"role":role, "content":content}));
    }

    let max_output_tokens = effective_max_output_tokens(request);
    let mut body = json!({
        "model":request.route().model,
        "max_tokens":max_output_tokens,
        "messages":messages,
        "stream":true,
    });
    body["cache_control"] = json!({ "type": "ephemeral" });
    if let Some(effort) = request.effort() {
        body["output_config"] = json!({ "effort": effort.as_str() });
    }
    if !system.is_empty() {
        body["system"] = Value::Array(system);
    }
    if !request.tools().is_empty() {
        body["tools"] = Value::Array(
            request
                .tools()
                .iter()
                .map(|tool| {
                    json!({
                        "name":wire_tool_name(&tool.name),
                        "input_schema":tool.schema,
                    })
                })
                .collect(),
        );
    }
    Ok(body)
}

fn effective_max_output_tokens(request: &ProviderRequest) -> u32 {
    request.max_output_tokens().unwrap_or_else(|| {
        crate::model_capabilities(&request.route().model).map_or(4096, |limits| {
            limits
                .max_output_tokens
                .min(DEFAULT_CANONICAL_MAX_OUTPUT_TOKENS)
        })
    })
}

fn anthropic_error_type(body: &[u8]) -> &'static str {
    let Ok(value) = serde_json::from_slice::<serde_json::Value>(body) else {
        return "unknown";
    };
    let Some(error_type) = value
        .pointer("/error/type")
        .and_then(serde_json::Value::as_str)
    else {
        return "unknown";
    };
    safe_anthropic_error_type(error_type)
}

fn anthropic_error_message(body: &[u8]) -> SafeProviderHttpErrorMessage {
    let message = serde_json::from_slice::<Value>(body)
        .ok()
        .and_then(|value| {
            value
                .get("error")
                .and_then(|error| error.get("message"))
                .and_then(Value::as_str)
                .map(str::to_owned)
        });
    SafeProviderHttpErrorMessage::from_untrusted(message.as_deref())
}

pub(super) fn safe_anthropic_error_type(error_type: &str) -> &'static str {
    match error_type {
        "invalid_request_error" => "invalid_request_error",
        "authentication_error" => "authentication_error",
        "billing_error" => "billing_error",
        "permission_error" => "permission_error",
        "not_found_error" => "not_found_error",
        "conflict_error" => "conflict_error",
        "request_too_large" => "request_too_large",
        "rate_limit_error" => "rate_limit_error",
        "api_error" => "api_error",
        "timeout_error" => "timeout_error",
        "overloaded_error" => "overloaded_error",
        _ => "unknown",
    }
}

#[cfg(test)]
mod native_search_tests {
    use super::parse_anthropic_native_results;
    use serde_json::json;

    #[test]
    fn native_sources_are_attributed_and_bounded() {
        let response = json!({
            "content": [{
                "type": "web_search_tool_result",
                "content": [
                    {"type": "web_search_result", "title": "First", "url": "https://example.com/1"},
                    {"type": "web_search_result", "title": "Second", "url": "https://example.com/2"}
                ]
            }, {
                "type": "text",
                "text": "A short cited excerpt.",
                "citations": [{"type": "web_search_result_location", "url": "https://example.com/1", "cited_text": "A short cited excerpt."}]
            }]
        });

        let results = parse_anthropic_native_results(&response, 2);

        assert_eq!(results.len(), 1);
        assert_eq!(results[0].title, "First");
        assert_eq!(results[0].url, "https://example.com/1");
        assert_eq!(results[0].snippet, "A short cited excerpt.");
    }
}
