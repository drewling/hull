use super::{
    AuthError, CredentialSource, EnvCredentialSource, OpenAiSiwcError, OpenAiSiwcSessionManager,
    shared::{tool_result_text, wire_tool_name, wire_tool_names},
};
use crate::{
    Capability, CapabilityAvailability, Provider, ProviderError, ProviderErrorClass, ProviderEvent,
    ProviderFuture, ProviderId, ProviderProtocolDiagnostic, ProviderRateLimitWindow,
    ProviderRequest, ProviderSearchResult, ProviderStream, RateLimitWindowKind, Route,
};
use futures_util::StreamExt;
use hull_core::{ContentBlock, ProviderCallId, Role, TokenUsage};
use reqwest::{Client, Response};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    sync::Arc,
    time::{Duration, SystemTime},
};
use tokio_util::sync::CancellationToken;

/// `OpenAI` Responses API adapter using HTTP and server-sent events.
///
/// HTTP client initialization failures are returned as transient provider errors when an
/// operation is attempted, rather than panicking during adapter construction.
pub struct OpenAiAdapter {
    client: Result<Client, ProviderError>,
    provider_id: ProviderId,
    base_url: String,
    credentials: OpenAiCredentials,
    store: bool,
}

#[derive(Clone)]
pub(super) enum OpenAiCredentials {
    ApiKey(Arc<dyn CredentialSource>),
    Siwc(Arc<OpenAiSiwcSessionManager>),
}

const DEFAULT_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const DEFAULT_IDLE_TIMEOUT: Duration = Duration::from_secs(600);
const MAX_DIAGNOSTIC_EVENT_TYPES: usize = 12;

impl OpenAiAdapter {
    /// Creates an adapter for the configured provider id with injected credentials and base URL.
    ///
    /// If the HTTP client cannot be initialized, provider operations return a transient error.
    #[must_use]
    pub fn new(
        provider_id: ProviderId,
        base_url: impl Into<String>,
        credentials: Arc<dyn CredentialSource>,
    ) -> Self {
        Self::with_timeouts(
            provider_id,
            base_url,
            OpenAiCredentials::ApiKey(credentials),
            DEFAULT_CONNECT_TIMEOUT,
            DEFAULT_IDLE_TIMEOUT,
        )
    }

    /// Creates an adapter with an optional per-read idle timeout.
    ///
    /// `None` disables only the read-idle timeout. Connection timeout and request cancellation
    /// remain active.
    #[must_use]
    pub fn new_with_idle_timeout(
        provider_id: ProviderId,
        base_url: impl Into<String>,
        credentials: Arc<dyn CredentialSource>,
        idle_timeout: Option<Duration>,
    ) -> Self {
        Self::with_optional_timeouts(
            provider_id,
            base_url,
            OpenAiCredentials::ApiKey(credentials),
            DEFAULT_CONNECT_TIMEOUT,
            idle_timeout,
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
        Self::with_optional_timeouts(
            provider_id,
            base_url,
            OpenAiCredentials::ApiKey(credentials),
            connect_timeout,
            idle_timeout,
        )
    }

    /// Creates an adapter that uses Hull's validated `ChatGPT` plan session.
    /// The adapter is pinned to `OpenAI`'s public Responses API and disables response storage.
    #[must_use]
    pub fn with_siwc(provider_id: ProviderId, sessions: Arc<OpenAiSiwcSessionManager>) -> Self {
        Self::with_timeouts(
            provider_id,
            "https://api.openai.com/v1",
            OpenAiCredentials::Siwc(sessions),
            DEFAULT_CONNECT_TIMEOUT,
            DEFAULT_IDLE_TIMEOUT,
        )
    }

    /// Creates a SIWC adapter with an optional per-read idle timeout.
    ///
    /// `None` disables only the read-idle timeout. Connection timeout and request cancellation
    /// remain active.
    #[must_use]
    pub fn with_siwc_and_idle_timeout(
        provider_id: ProviderId,
        sessions: Arc<OpenAiSiwcSessionManager>,
        idle_timeout: Option<Duration>,
    ) -> Self {
        Self::with_optional_timeouts(
            provider_id,
            "https://api.openai.com/v1",
            OpenAiCredentials::Siwc(sessions),
            DEFAULT_CONNECT_TIMEOUT,
            idle_timeout,
        )
    }

    /// Creates a SIWC adapter with configured connection and optional read-idle timeouts.
    #[must_use]
    pub fn with_siwc_and_timeouts(
        provider_id: ProviderId,
        sessions: Arc<OpenAiSiwcSessionManager>,
        connect_timeout: Duration,
        idle_timeout: Option<Duration>,
    ) -> Self {
        Self::with_optional_timeouts(
            provider_id,
            "https://api.openai.com/v1",
            OpenAiCredentials::Siwc(sessions),
            connect_timeout,
            idle_timeout,
        )
    }

    pub(super) fn with_timeouts(
        provider_id: ProviderId,
        base_url: impl Into<String>,
        credentials: OpenAiCredentials,
        connect_timeout: Duration,
        idle_timeout: Duration,
    ) -> Self {
        Self::with_optional_timeouts(
            provider_id,
            base_url,
            credentials,
            connect_timeout,
            Some(idle_timeout),
        )
    }

    fn with_optional_timeouts(
        provider_id: ProviderId,
        base_url: impl Into<String>,
        credentials: OpenAiCredentials,
        connect_timeout: Duration,
        idle_timeout: Option<Duration>,
    ) -> Self {
        let mut builder = Client::builder()
            .redirect(reqwest::redirect::Policy::none())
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
            store: false,
        }
    }

    /// Creates a development adapter for the configured provider id using `OPENAI_API_KEY`.
    #[must_use]
    pub fn from_env(provider_id: ProviderId, base_url: impl Into<String>) -> Self {
        Self::new(
            provider_id,
            base_url,
            Arc::new(EnvCredentialSource::openai()),
        )
    }

    /// Enables or disables response storage. Storage is disabled by default.
    #[must_use]
    pub fn with_storage(mut self, store: bool) -> Self {
        self.store = store;
        self
    }

    fn responses_url(&self) -> String {
        if self.base_url.ends_with("/v1") {
            format!("{}/responses", self.base_url)
        } else {
            format!("{}/v1/responses", self.base_url)
        }
    }

    fn input_tokens_url(&self) -> String {
        format!("{}/input_tokens", self.responses_url())
    }
}

impl Provider for OpenAiAdapter {
    fn capabilities(&self, _route: &crate::Route) -> CapabilityAvailability {
        [Capability::Streaming, Capability::ToolCalls]
            .into_iter()
            .collect()
    }

    fn native_web_search_provider(&self, route: &Route) -> Option<&'static str> {
        (route.provider == self.provider_id
            && route.endpoint().trim_end_matches('/') == self.base_url
            && self.base_url == "https://api.openai.com/v1"
            && matches!(
                route.model.as_str(),
                "gpt-6-luna" | "gpt-6-astra" | "gpt-6.1-sol"
            )
            && route.credential.is_some())
        .then_some("openai")
    }

    fn native_web_search(
        &self,
        route: &Route,
        query: &str,
        max_results: usize,
        cancellation: CancellationToken,
    ) -> ProviderFuture<'_, Result<Vec<ProviderSearchResult>, ProviderError>> {
        let client = self.client.clone();
        let url = self.responses_url();
        let provider_id = self.provider_id.clone();
        let base_url = self.base_url.clone();
        let credentials = self.credentials.clone();
        let store = self.store;
        let route = route.clone();
        let query = query.to_owned();
        Box::pin(async move {
            if cancellation.is_cancelled() {
                return Err(ProviderError::Cancelled);
            }
            if route.provider != provider_id
                || route.endpoint().trim_end_matches('/') != base_url
                || base_url != "https://api.openai.com/v1"
                || !matches!(
                    route.model.as_str(),
                    "gpt-6-luna" | "gpt-6-astra" | "gpt-6.1-sol"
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
            let (secret, siwc) = match credentials {
                OpenAiCredentials::ApiKey(source) => (
                    source
                        .resolve(credential_ref)
                        .map_err(AuthError::into_provider_error)?,
                    false,
                ),
                OpenAiCredentials::Siwc(sessions) => (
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
            let body = json!({
                "model": route.model,
                "input": format!("Search the web once for sources matching this query. For each source, return a very short AI-generated summary linked with a citation, and no general answer: {query}"),
                "tools": [{"type": "web_search", "search_context_size": "low"}],
                "tool_choice": "required",
                "include": ["web_search_call.action.sources"],
                "max_output_tokens": 256,
                "max_tool_calls": 1,
                "store": !siwc && store,
            });
            let response = super::shared::send_cancellable(
                client
                    .post(url)
                    .bearer_auth(secret.expose())
                    .header("content-type", "application/json")
                    .json(&body),
                &cancellation,
            )
            .await?;
            let response =
                super::shared::checked_response(response, &cancellation, |_, error, _| error)
                    .await?;
            let value = super::shared::response_json_bounded(response, &cancellation).await?;
            Ok(parse_openai_native_results(&value, max_results))
        })
    }

    fn oauth_rate_limit_window_kinds(
        &self,
        route: &crate::Route,
    ) -> Option<Vec<RateLimitWindowKind>> {
        matches!(&self.credentials, OpenAiCredentials::Siwc(_))
            .then_some(
                [
                    RateLimitWindowKind::Requests,
                    RateLimitWindowKind::Tokens,
                    RateLimitWindowKind::ProjectTokens,
                ]
                .into(),
            )
            .filter(|_| {
                route.provider == self.provider_id
                    && route.endpoint().trim_end_matches('/') == self.base_url
                    && route.credential.is_some()
            })
    }

    fn oauth_session_expires_at(
        &self,
        route: &crate::Route,
    ) -> Option<ProviderFuture<'_, Result<Option<u64>, ProviderError>>> {
        let OpenAiCredentials::Siwc(sessions) = &self.credentials else {
            return None;
        };
        if route.provider != self.provider_id
            || route.endpoint().trim_end_matches('/') != self.base_url
        {
            return None;
        }
        let sessions = Arc::clone(sessions);
        let credential_ref = route.credential.clone()?;
        Some(Box::pin(async move {
            sessions
                .session_expires_at(&credential_ref)
                .await
                .map_err(map_openai_session_expiry_error)
        }))
    }

    fn count_input_tokens(
        &self,
        request: ProviderRequest,
        cancellation: CancellationToken,
    ) -> ProviderFuture<'_, Result<u32, ProviderError>> {
        let client = self.client.clone();
        let url = self.input_tokens_url();
        let provider_id = self.provider_id.clone();
        let base_url = self.base_url.clone();
        let credentials = self.credentials.clone();

        Box::pin(async move {
            if cancellation.is_cancelled() {
                return Err(ProviderError::Cancelled);
            }
            if request.route().provider != provider_id
                || request.route().endpoint().trim_end_matches('/') != base_url
                || base_url != "https://api.openai.com/v1"
                || request.route().model != "gpt-6-luna"
                || !request.tools().is_empty()
            {
                return Err(ProviderError::UnsupportedCapability);
            }
            let client = client?;
            let credential_ref = request
                .route()
                .credential
                .as_ref()
                .ok_or(ProviderError::Authentication)?;
            let OpenAiCredentials::ApiKey(source) = credentials else {
                return Err(ProviderError::UnsupportedCapability);
            };
            let mut body = request_body(&request, false)?;
            body.as_object_mut()
                .ok_or(ProviderError::InvalidRequest)?
                .remove("stream");
            body.as_object_mut()
                .ok_or(ProviderError::InvalidRequest)?
                .remove("max_output_tokens");
            body.as_object_mut()
                .ok_or(ProviderError::InvalidRequest)?
                .remove("reasoning");
            let secret = source
                .resolve(credential_ref)
                .map_err(AuthError::into_provider_error)?;
            let request = client
                .post(url)
                .bearer_auth(secret.expose())
                .header("content-type", "application/json")
                .json(&body);
            let response = super::shared::send_cancellable(request, &cancellation).await?;
            let response =
                super::shared::checked_response(response, &cancellation, |_, error, _| error)
                    .await?;
            if response
                .content_length()
                .is_some_and(|length| length > 4096)
            {
                return Err(ProviderError::Protocol);
            }
            let mut stream = response.bytes_stream();
            let mut bytes = Vec::new();
            while let Some(chunk) = stream.next().await {
                if cancellation.is_cancelled() {
                    return Err(ProviderError::Cancelled);
                }
                let chunk = chunk.map_err(super::shared::map_transport_error)?;
                if bytes.len().saturating_add(chunk.len()) > 4096 {
                    return Err(ProviderError::Protocol);
                }
                bytes.extend_from_slice(&chunk);
            }
            let value: Value = serde_json::from_slice(&bytes).map_err(|source| {
                ProviderError::with_source(ProviderErrorClass::Protocol, source)
            })?;
            parse_input_token_count(&value)
        })
    }

    fn stream(
        &self,
        request: ProviderRequest,
        cancellation: CancellationToken,
    ) -> ProviderFuture<'_, Result<ProviderStream, ProviderError>> {
        let client = self.client.clone();
        let url = self.responses_url();
        let provider_id = self.provider_id.clone();
        let base_url = self.base_url.clone();
        let store = self.store;
        let credentials = self.credentials.clone();

        Box::pin(async move {
            if cancellation.is_cancelled() {
                return Err(ProviderError::Cancelled);
            }
            if request.route().provider != provider_id
                || request.route().endpoint().trim_end_matches('/') != base_url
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
            let (secret, siwc) = match credentials {
                OpenAiCredentials::ApiKey(source) => (
                    source
                        .resolve(credential_ref)
                        .map_err(AuthError::into_provider_error)?,
                    false,
                ),
                OpenAiCredentials::Siwc(sessions) => (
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
            let mut body = request_body(&request, siwc)?;
            body["store"] = json!(if siwc { false } else { store });
            let response = {
                let request = client
                    .post(url)
                    .bearer_auth(secret.expose())
                    .header("content-type", "application/json")
                    .json(&body);
                super::shared::send_cancellable(request, &cancellation).await?
            };
            let http_status = response.status().as_u16();
            let response =
                super::shared::checked_response(response, &cancellation, |status, error, _| {
                    match error {
                        // Distinguish an upstream 401/403 from a local OAuth session failure without
                        // changing the authentication failure kind or retaining provider response data.
                        ProviderError::Authentication => ProviderError::HttpResponse {
                            status,
                            error_type: "authentication_error",
                            source: Box::new(ProviderError::Authentication),
                        },
                        other => other,
                    }
                })
                .await
                .map_err(|error| match error {
                    ProviderError::Protocol => http_protocol_diagnostic(http_status),
                    other => other,
                })?;
            let rate_limits = if siwc {
                crate::rate_limit::openai_windows(response.headers(), SystemTime::now())
            } else {
                Vec::new()
            };
            let state = OpenAiStreamState::new(response, cancellation, tool_names, rate_limits);
            let stream =
                futures_util::stream::unfold(
                    state,
                    |state| async move { state.next_event().await },
                );
            Ok(Box::pin(stream) as ProviderStream)
        })
    }
}

fn parse_openai_native_results(value: &Value, max_results: usize) -> Vec<ProviderSearchResult> {
    let citations = openai_citations(value);
    value
        .pointer("/output")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|item| item.get("type").and_then(Value::as_str) == Some("web_search_call"))
        .flat_map(|item| {
            item.pointer("/action/sources")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
        })
        .filter_map(|result| {
            let url = result.get("url").and_then(Value::as_str)?;
            let (title, cited_summary) = citations.get(url)?;
            let snippet = result
                .get("snippet")
                .or_else(|| result.get("description"))
                .and_then(Value::as_str)
                .map_or_else(
                    || format!("AI-generated summary: {cited_summary}"),
                    str::to_owned,
                );
            if snippet.trim().is_empty() {
                return None;
            }
            Some(ProviderSearchResult {
                title: title.clone(),
                url: url.to_owned(),
                snippet,
            })
        })
        .take(max_results)
        .collect()
}

fn openai_citations(value: &Value) -> BTreeMap<String, (String, String)> {
    let mut citations = BTreeMap::new();
    for content in value
        .pointer("/output")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|item| item.get("type").and_then(Value::as_str) == Some("message"))
        .flat_map(|message| {
            message
                .get("content")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
        })
    {
        let Some(text) = content.get("text").and_then(Value::as_str) else {
            continue;
        };
        for annotation in content
            .get("annotations")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter(|annotation| {
                annotation.get("type").and_then(Value::as_str) == Some("url_citation")
            })
        {
            let (Some(url), Some(title), Some(start), Some(end)) = (
                annotation.get("url").and_then(Value::as_str),
                annotation.get("title").and_then(Value::as_str),
                annotation.get("start_index").and_then(Value::as_u64),
                annotation.get("end_index").and_then(Value::as_u64),
            ) else {
                continue;
            };
            let length = end.saturating_sub(start);
            let (Ok(start), Ok(length)) = (usize::try_from(start), usize::try_from(length)) else {
                continue;
            };
            let excerpt: String = text.chars().skip(start).take(length).collect();
            if !excerpt.trim().is_empty() {
                citations
                    .entry(url.to_owned())
                    .or_insert_with(|| (title.to_owned(), excerpt));
            }
        }
    }
    citations
}

#[cfg(test)]
mod native_search_tests {
    use super::parse_openai_native_results;
    use serde_json::json;

    #[test]
    fn native_sources_are_attributed_and_bounded() {
        let response = json!({
            "output": [{
                "type": "web_search_call",
                "action": {"type": "search", "sources": [
                    {"type": "url", "url": "https://example.com/1"},
                    {"type": "url", "url": "https://example.com/2"}
                ]}
            }, {
                "type": "message",
                "content": [{
                    "text": "One summary",
                    "annotations": [{"type": "url_citation", "url": "https://example.com/1", "title": "First", "start_index": 0, "end_index": 12}]
                }]
            }]
        });

        let results = parse_openai_native_results(&response, 2);

        assert_eq!(results.len(), 1);
        assert_eq!(results[0].title, "First");
        assert_eq!(results[0].url, "https://example.com/1");
        assert_eq!(results[0].snippet, "AI-generated summary: One summary");
    }
}

fn map_openai_session_expiry_error(source: OpenAiSiwcError) -> ProviderError {
    let class = if source.is_keychain_denied() {
        ProviderErrorClass::KeychainAccessDenied
    } else {
        ProviderErrorClass::CredentialStateUnavailable
    };
    ProviderError::with_source(class, source)
}

fn parse_input_token_count(value: &Value) -> Result<u32, ProviderError> {
    let count = value
        .get("input_tokens")
        .and_then(Value::as_u64)
        .ok_or(ProviderError::Protocol)?;
    response_u32(count)
}

fn response_u32(value: u64) -> Result<u32, ProviderError> {
    u32::try_from(value)
        .map_err(|source| ProviderError::with_source(ProviderErrorClass::Protocol, source))
}

fn request_body(request: &ProviderRequest, siwc: bool) -> Result<Value, ProviderError> {
    wire_tool_names(request.tools())?;
    let input = request_input(request, siwc)?;
    let mut body = json!({
        "model": request.route().model,
        "input": input,
        "stream": true,
    });
    if !siwc && let Some(max_output_tokens) = request.max_output_tokens() {
        body["max_output_tokens"] = json!(max_output_tokens);
    }
    if let Some(effort) = request.effort() {
        body["reasoning"] = json!({ "effort": effort.as_str() });
    }
    if siwc {
        let instructions = request
            .messages()
            .iter()
            .filter(|message| message.role() == Role::System)
            .flat_map(hull_core::Message::content)
            .filter_map(|block| match block {
                ContentBlock::Text { text } => Some(text.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n");
        body["instructions"] = json!(if instructions.is_empty() {
            "You are a helpful assistant.".to_owned()
        } else {
            instructions
        });
    }
    if !request.tools().is_empty() {
        body["tools"] = Value::Array(
            request
                .tools()
                .iter()
                .map(|tool| {
                    json!({
                        "type": "function",
                        "name": wire_tool_name(&tool.name),
                        "parameters": tool.schema,
                        "strict": false,
                    })
                })
                .collect(),
        );
    }
    Ok(body)
}

fn request_input(request: &ProviderRequest, siwc: bool) -> Result<Vec<Value>, ProviderError> {
    let mut input = Vec::new();
    let mut call_ids = BTreeMap::new();
    let mut provider_ids = BTreeSet::new();
    for message in request.messages() {
        for block in message.content() {
            match block {
                ContentBlock::Text { text } => {
                    if siwc && message.role() == Role::System {
                        continue;
                    }
                    input.push(json!({
                        "role": match message.role() {
                            Role::System => "system",
                            Role::User => "user",
                            Role::Assistant => "assistant",
                            Role::Tool => return Err(ProviderError::InvalidRequest),
                        },
                        "content": text,
                    }));
                }
                ContentBlock::Image { .. } => return Err(ProviderError::UnsupportedCapability),
                ContentBlock::ToolCall(call) => {
                    if message.role() != Role::Assistant {
                        return Err(ProviderError::InvalidRequest);
                    }
                    let call_id = call
                        .provider_call_id()
                        .ok_or(ProviderError::InvalidRequest)?
                        .to_string();
                    if !provider_ids.insert(call_id.clone())
                        || call_ids.insert(call.id(), call_id.clone()).is_some()
                    {
                        return Err(ProviderError::InvalidRequest);
                    }
                    input.push(json!({
                        "type": "function_call",
                        "call_id": call_id,
                        "name": wire_tool_name(call.name()),
                        "arguments": call.arguments().to_string(),
                    }));
                }
                ContentBlock::ToolResult(result) => {
                    if message.role() != Role::Tool {
                        return Err(ProviderError::InvalidRequest);
                    }
                    let call_id = call_ids
                        .get(&result.call_id())
                        .cloned()
                        .ok_or(ProviderError::InvalidRequest)?;
                    input.push(json!({
                        "type": "function_call_output",
                        "call_id": call_id,
                        "output": tool_result_text(result.outcome()),
                    }));
                }
            }
        }
    }

    Ok(input)
}

struct ActiveTool {
    call_id: ProviderCallId,
    name: String,
    arguments: String,
}

struct OpenAiStreamState {
    events: super::shared::SseResponseStream,
    http_status: u16,
    cancellation: CancellationToken,
    pending: VecDeque<Result<ProviderEvent, ProviderError>>,
    tools: BTreeMap<u32, ActiveTool>,
    tool_names: BTreeMap<String, String>,
    seen_call_ids: BTreeSet<ProviderCallId>,
    event_types: Vec<&'static str>,
    error_type: Option<&'static str>,
    usage: TokenUsage,
    done: bool,
    completed: bool,
}

impl OpenAiStreamState {
    fn new(
        response: Response,
        cancellation: CancellationToken,
        tool_names: BTreeMap<String, String>,
        rate_limits: Vec<ProviderRateLimitWindow>,
    ) -> Self {
        let http_status = response.status().as_u16();
        let pending = rate_limits
            .into_iter()
            .map(|window| Ok(ProviderEvent::RateLimitWindow(window)))
            .collect();
        Self {
            events: super::shared::SseResponseStream::new(response, cancellation.clone()),
            http_status,
            cancellation,
            pending,
            tools: BTreeMap::new(),
            tool_names,
            seen_call_ids: BTreeSet::new(),
            event_types: Vec::with_capacity(MAX_DIAGNOSTIC_EVENT_TYPES),
            error_type: None,
            usage: TokenUsage::default(),
            done: false,
            completed: false,
        }
    }

    async fn next_event(mut self) -> Option<(Result<ProviderEvent, ProviderError>, Self)> {
        loop {
            if self.done && self.pending.is_empty() {
                return None;
            }
            if self.cancellation.is_cancelled() {
                self.done = true;
                self.pending.clear();
                return Some((Err(ProviderError::Cancelled), self));
            }
            if let Some(event) = self.pending.pop_front() {
                return Some((event, self));
            }
            if self.done {
                return None;
            }

            match self.events.next_data().await {
                Ok(Some(event)) => {
                    if let Err(error) = self.consume_event(&event) {
                        self.done = true;
                        self.pending.push_back(Err(error));
                    }
                }
                Ok(None) => {
                    self.done = true;
                    if !self.completed || !self.tools.is_empty() {
                        let error = self.protocol_diagnostic("stream_end");
                        self.pending.push_back(Err(error));
                    }
                }
                Err(error) => {
                    self.done = true;
                    let error = self.diagnose_protocol_error(error, "sse_framing");
                    self.pending.push_back(Err(error));
                }
            }
        }
    }

    fn consume_event(&mut self, data: &str) -> Result<(), ProviderError> {
        let event: Value = serde_json::from_str(data).map_err(|_| {
            self.record_event_type("other");
            self.protocol_diagnostic("other")
        })?;
        let event_type = event.get("type").and_then(Value::as_str);
        let safe_type = event_type.map_or("other", safe_openai_event_type);
        self.record_event_type(safe_type);

        let result = (|| {
            match event_type {
                Some("response.output_text.delta") => {
                    let delta = event
                        .get("delta")
                        .and_then(Value::as_str)
                        .ok_or(ProviderError::Protocol)?;
                    self.pending
                        .push_back(Ok(ProviderEvent::TextDelta(delta.to_owned())));
                }
                Some("response.output_item.added") => self.output_item_added(&event)?,
                Some("response.function_call_arguments.delta") => {
                    self.function_arguments_delta(&event)?;
                }
                Some("response.function_call_arguments.done") => {
                    self.function_arguments_done(&event)?;
                }
                Some("response.output_item.done") => self.output_item_done(&event)?,
                Some("response.completed" | "response.incomplete") => {
                    if self.completed || !self.tools.is_empty() {
                        return Err(ProviderError::Protocol);
                    }
                    if let Some(usage) = event.pointer("/response/usage") {
                        self.usage.input = usage
                            .get("input_tokens")
                            .and_then(Value::as_u64)
                            .unwrap_or(0);
                        self.usage.output = usage
                            .get("output_tokens")
                            .and_then(Value::as_u64)
                            .unwrap_or(0);
                        let input_details = usage.get("input_tokens_details");
                        self.usage.cache_read = input_details
                            .and_then(|details| details.get("cached_tokens"))
                            .and_then(Value::as_u64);
                        self.usage.cache_write = input_details
                            .and_then(|details| details.get("cache_write_tokens"))
                            .and_then(Value::as_u64);
                        self.usage.cache_write_details = input_details
                            .and_then(|details| details.get("cache_write_tokens_details"))
                            .map(|details| hull_core::CacheWriteDetails::OpenAi {
                                cache_write_30m: details
                                    .get("ttl_30m_tokens")
                                    .and_then(Value::as_u64),
                                cache_write_12h: details
                                    .get("ttl_12h_tokens")
                                    .and_then(Value::as_u64),
                            });
                    }
                    self.completed = true;
                    self.pending.push_back(Ok(ProviderEvent::Usage(self.usage)));
                    if event_type == Some("response.incomplete") {
                        self.pending.push_back(Ok(ProviderEvent::Incomplete));
                    } else {
                        self.pending.push_back(Ok(ProviderEvent::Completed));
                    }
                }
                Some("response.failed" | "error") => {
                    let error = map_api_error(&event);
                    if matches!(&error, ProviderError::Protocol) {
                        self.error_type = Some(safe_api_error_code(&event));
                    }
                    return Err(error);
                }
                Some(_) => {}
                None => return Err(ProviderError::Protocol),
            }
            Ok(())
        })();

        result.map_err(|error| self.diagnose_protocol_error(error, safe_type))
    }

    fn record_event_type(&mut self, event_type: &'static str) {
        if self.event_types.len() < MAX_DIAGNOSTIC_EVENT_TYPES {
            self.event_types.push(event_type);
        }
    }

    fn protocol_diagnostic(&self, event_type: &'static str) -> ProviderError {
        ProviderError::ProtocolDiagnostic {
            diagnostic: Box::new(ProviderProtocolDiagnostic {
                http_status: Some(self.http_status),
                error_type: self.error_type,
                event_type,
                block_type: None,
                delta_type: None,
                event_types: self.event_types.clone().into_boxed_slice(),
                open_tool_blocks: self.tools.len(),
                stop_reason: None,
                stop_seen: self.completed,
                anthropic_tool_use_start: None,
            }),
            source: None,
        }
    }

    fn diagnose_protocol_error(
        &self,
        error: ProviderError,
        event_type: &'static str,
    ) -> ProviderError {
        match error {
            ProviderError::Protocol => self.protocol_diagnostic(event_type),
            ProviderError::Caused {
                class: ProviderErrorClass::Protocol,
                source,
            } => self
                .protocol_diagnostic(event_type)
                .with_protocol_diagnostic_source(*source),
            other => other,
        }
    }

    fn output_item_added(&mut self, event: &Value) -> Result<(), ProviderError> {
        let index = output_index(event)?;
        let Some(item) = event.get("item") else {
            return Err(ProviderError::Protocol);
        };
        if item.get("type").and_then(Value::as_str) != Some("function_call") {
            return Ok(());
        }
        let call_id = item
            .get("call_id")
            .and_then(Value::as_str)
            .ok_or(ProviderError::Protocol)?;
        let call_id = ProviderCallId::new(call_id)
            .map_err(|source| ProviderError::with_source(ProviderErrorClass::Protocol, source))?;
        let wire_name = item
            .get("name")
            .and_then(Value::as_str)
            .ok_or(ProviderError::Protocol)?;
        let name = self
            .tool_names
            .get(wire_name)
            .ok_or(ProviderError::Protocol)?
            .clone();
        if self.tools.contains_key(&index) || !self.seen_call_ids.insert(call_id.clone()) {
            return Err(ProviderError::Protocol);
        }
        self.pending.push_back(Ok(ProviderEvent::ToolCallStarted {
            index,
            provider_call_id: call_id.clone(),
            name: name.clone(),
        }));
        self.tools.insert(
            index,
            ActiveTool {
                call_id,
                name,
                arguments: String::new(),
            },
        );
        Ok(())
    }

    fn function_arguments_delta(&mut self, event: &Value) -> Result<(), ProviderError> {
        let index = output_index(event)?;
        let delta = event
            .get("delta")
            .and_then(Value::as_str)
            .ok_or(ProviderError::Protocol)?;
        let tool = self.tools.get_mut(&index).ok_or(ProviderError::Protocol)?;
        tool.arguments.push_str(delta);
        self.pending
            .push_back(Ok(ProviderEvent::ToolCallArgumentsDelta {
                index,
                fragment: delta.to_owned(),
            }));
        Ok(())
    }

    fn function_arguments_done(&mut self, event: &Value) -> Result<(), ProviderError> {
        let index = output_index(event)?;
        let arguments = event
            .get("arguments")
            .and_then(Value::as_str)
            .ok_or(ProviderError::Protocol)?;
        let tool = self.tools.get_mut(&index).ok_or(ProviderError::Protocol)?;
        if !tool.arguments.is_empty() && tool.arguments != arguments {
            return Err(ProviderError::Protocol);
        }
        arguments.clone_into(&mut tool.arguments);
        Ok(())
    }

    fn output_item_done(&mut self, event: &Value) -> Result<(), ProviderError> {
        let index = output_index(event)?;
        let Some(item) = event.get("item") else {
            return Err(ProviderError::Protocol);
        };
        if item.get("type").and_then(Value::as_str) != Some("function_call") {
            return Ok(());
        }
        let Some(tool) = self.tools.remove(&index) else {
            return Err(ProviderError::Protocol);
        };
        if item.get("call_id").and_then(Value::as_str) != Some(tool.call_id.as_str())
            || item.get("name").and_then(Value::as_str) != Some(wire_tool_name(&tool.name).as_str())
        {
            return Err(ProviderError::Protocol);
        }
        let arguments = if tool.arguments.is_empty() {
            let final_arguments = item
                .get("arguments")
                .and_then(Value::as_str)
                .unwrap_or_default();
            if final_arguments.is_empty() {
                json!({})
            } else {
                serde_json::from_str(final_arguments).map_err(|source| {
                    ProviderError::with_source(ProviderErrorClass::Protocol, source)
                })?
            }
        } else {
            serde_json::from_str(&tool.arguments).map_err(|source| {
                ProviderError::with_source(ProviderErrorClass::Protocol, source)
            })?
        };
        self.pending.push_back(Ok(ProviderEvent::ToolCallComplete {
            index,
            provider_call_id: tool.call_id,
            name: tool.name,
            arguments,
        }));
        Ok(())
    }
}

fn output_index(event: &Value) -> Result<u32, ProviderError> {
    let value = event
        .get("output_index")
        .and_then(Value::as_u64)
        .ok_or(ProviderError::Protocol)?;
    response_u32(value)
}

fn http_protocol_diagnostic(status: u16) -> ProviderError {
    ProviderError::ProtocolDiagnostic {
        diagnostic: Box::new(ProviderProtocolDiagnostic {
            http_status: Some(status),
            error_type: Some("http_protocol_error"),
            event_type: "http_response",
            block_type: None,
            delta_type: None,
            event_types: vec!["http_response"].into_boxed_slice(),
            open_tool_blocks: 0,
            stop_reason: None,
            stop_seen: false,
            anthropic_tool_use_start: None,
        }),
        source: None,
    }
}

fn safe_openai_event_type(value: &str) -> &'static str {
    match value {
        "response.created" => "response.created",
        "response.in_progress" => "response.in_progress",
        "response.queued" => "response.queued",
        "response.output_item.added" => "response.output_item.added",
        "response.output_item.done" => "response.output_item.done",
        "response.output_text.delta" => "response.output_text.delta",
        "response.function_call_arguments.delta" => "response.function_call_arguments.delta",
        "response.function_call_arguments.done" => "response.function_call_arguments.done",
        "response.completed" => "response.completed",
        "response.incomplete" => "response.incomplete",
        "response.failed" => "response.failed",
        "error" => "error",
        _ => "other",
    }
}

fn safe_api_error_code(event: &Value) -> &'static str {
    let code = api_error_code(event);
    match code {
        Some("rate_limit_exceeded") => "rate_limit_exceeded",
        Some("server_error") => "server_error",
        Some("service_unavailable") => "service_unavailable",
        Some("invalid_api_key") => "invalid_api_key",
        Some("authentication_error") => "authentication_error",
        Some("context_length_exceeded") => "context_length_exceeded",
        Some("invalid_request_error") => "invalid_request_error",
        Some(_) => safe_api_error_type(event).unwrap_or("other"),
        None => safe_api_error_type(event).unwrap_or("missing"),
    }
}

fn map_api_error(event: &Value) -> ProviderError {
    let code = api_error_code(event).unwrap_or_default();
    match code {
        "rate_limit_exceeded" => ProviderError::RateLimited { retry_after: None },
        "server_error" | "service_unavailable" => ProviderError::Transient,
        "invalid_api_key" | "authentication_error" => ProviderError::Authentication,
        "context_length_exceeded" => ProviderError::ContextWindowExceeded,
        "invalid_request_error" => ProviderError::InvalidRequest,
        _ => match safe_api_error_type(event) {
            Some("rate_limit_exceeded") => ProviderError::RateLimited { retry_after: None },
            Some("server_error" | "service_unavailable") => ProviderError::Transient,
            Some("invalid_api_key" | "authentication_error") => ProviderError::Authentication,
            Some("invalid_request_error") => ProviderError::InvalidRequest,
            _ => ProviderError::Protocol,
        },
    }
}

fn api_error_code(event: &Value) -> Option<&str> {
    event
        .pointer("/response/error/code")
        .or_else(|| event.pointer("/error/code"))
        .or_else(|| {
            (event.get("type").and_then(Value::as_str) == Some("error"))
                .then(|| event.get("code"))
                .flatten()
        })
        .and_then(Value::as_str)
}

fn safe_api_error_type(event: &Value) -> Option<&'static str> {
    let error_type = event
        .pointer("/response/error/type")
        .or_else(|| event.pointer("/error/type"))
        .and_then(Value::as_str)?;
    match error_type {
        "rate_limit_exceeded" => Some("rate_limit_exceeded"),
        "server_error" => Some("server_error"),
        "service_unavailable" => Some("service_unavailable"),
        "invalid_api_key" => Some("invalid_api_key"),
        "authentication_error" => Some("authentication_error"),
        "invalid_request_error" => Some("invalid_request_error"),
        _ => None,
    }
}

#[cfg(test)]
#[path = "openai_tests.rs"]
mod tests;
