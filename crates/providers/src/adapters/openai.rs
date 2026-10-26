use super::{CredentialSource, EnvCredentialSource, OpenAiSiwcSessionManager};
use crate::{
    Capability, CapabilityAvailability, Provider, ProviderError, ProviderErrorClass, ProviderEvent,
    ProviderFuture, ProviderId, ProviderRateLimitWindow, ProviderRequest, ProviderStream,
    RateLimitWindowKind, SseDecoder,
};
use futures_util::{
    StreamExt,
    future::{Either, select},
    pin_mut,
};
use hull_core::{ContentBlock, ProviderCallId, Role, TokenUsage, ToolOutcome, ToolSchema};
use reqwest::{Client, Response, StatusCode};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    sync::Arc,
    time::{Duration, SystemTime},
};
use tokio_util::sync::CancellationToken;

/// `OpenAI` Responses API adapter using HTTP and server-sent events.
pub struct OpenAiAdapter {
    client: Client,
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
const DEFAULT_IDLE_TIMEOUT: Duration = Duration::from_secs(60);

impl OpenAiAdapter {
    /// Creates an adapter for the configured provider id with injected credentials and base URL.
    ///
    /// # Panics
    /// Panics only if static HTTP client configuration cannot be initialized.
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

    pub(super) fn with_timeouts(
        provider_id: ProviderId,
        base_url: impl Into<String>,
        credentials: OpenAiCredentials,
        connect_timeout: Duration,
        idle_timeout: Duration,
    ) -> Self {
        Self {
            client: Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .connect_timeout(connect_timeout)
                .read_timeout(idle_timeout)
                .build()
                .expect("static reqwest client configuration is valid"),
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
                .map_err(|source| {
                    ProviderError::with_source(
                        ProviderErrorClass::CredentialStateUnavailable,
                        source,
                    )
                })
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
            let credential_ref = request
                .route()
                .credential
                .as_ref()
                .ok_or(ProviderError::Authentication)?;
            let siwc = matches!(&credentials, OpenAiCredentials::Siwc(_));
            let mut body = request_body(&request, siwc)?;
            body.as_object_mut()
                .ok_or(ProviderError::InvalidRequest)?
                .remove("stream");
            body.as_object_mut()
                .ok_or(ProviderError::InvalidRequest)?
                .remove("max_output_tokens");
            body.as_object_mut()
                .ok_or(ProviderError::InvalidRequest)?
                .remove("reasoning");
            let secret = match credentials {
                OpenAiCredentials::ApiKey(source) => {
                    source.resolve(credential_ref).map_err(|source| {
                        ProviderError::with_source(ProviderErrorClass::Authentication, source)
                    })?
                }
                OpenAiCredentials::Siwc(_) => return conservative_input_token_estimate(&body),
            };
            let send = client
                .post(url)
                .bearer_auth(secret.expose())
                .header("content-type", "application/json")
                .json(&body)
                .send();
            pin_mut!(send);
            let cancellation_wait = cancellation.clone();
            let cancelled = cancellation_wait.cancelled();
            pin_mut!(cancelled);
            let response = match select(cancelled, send).await {
                Either::Left(_) => return Err(ProviderError::Cancelled),
                Either::Right((response, _)) => {
                    response.map_err(|error| map_transport_error(&error))?
                }
            };
            let response = checked_response(response).await?;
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
                let chunk = chunk.map_err(|error| map_transport_error(&error))?;
                if bytes.len().saturating_add(chunk.len()) > 4096 {
                    return Err(ProviderError::Protocol);
                }
                bytes.extend_from_slice(&chunk);
            }
            let value: Value = serde_json::from_slice(&bytes).map_err(|source| {
                ProviderError::with_source(ProviderErrorClass::Protocol, source)
            })?;
            let count = value
                .get("input_tokens")
                .and_then(Value::as_u64)
                .and_then(|value| u32::try_from(value).ok())
                .ok_or(ProviderError::Protocol)?;
            Ok(count)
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
            let tool_names = openai_tool_names(request.tools())?;
            let credential_ref = request
                .route()
                .credential
                .as_ref()
                .ok_or(ProviderError::Authentication)?;
            let (secret, siwc) = match credentials {
                OpenAiCredentials::ApiKey(source) => (
                    source.resolve(credential_ref).map_err(|source| {
                        ProviderError::with_source(ProviderErrorClass::Authentication, source)
                    })?,
                    false,
                ),
                OpenAiCredentials::Siwc(sessions) => (
                    sessions
                        .valid_access_token(credential_ref)
                        .await
                        .map_err(|source| {
                            ProviderError::with_source(ProviderErrorClass::Authentication, source)
                        })?,
                    true,
                ),
            };
            let mut body = request_body(&request, siwc)?;
            body["store"] = json!(if siwc { false } else { store });
            let response = {
                let send = client
                    .post(url)
                    .bearer_auth(secret.expose())
                    .header("content-type", "application/json")
                    .json(&body);
                let send = send.send();
                pin_mut!(send);
                let cancellation_wait = cancellation.clone();
                let cancelled = cancellation_wait.cancelled();
                pin_mut!(cancelled);
                match select(cancelled, send).await {
                    Either::Left(_) => return Err(ProviderError::Cancelled),
                    Either::Right((response, _)) => {
                        response.map_err(|error| map_transport_error(&error))?
                    }
                }
            };
            let response = checked_response(response).await?;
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

fn conservative_input_token_estimate(body: &Value) -> Result<u32, ProviderError> {
    const TOKEN_MARGIN: usize = 256;
    let serialized = serde_json::to_vec(body)
        .map_err(|source| ProviderError::with_source(ProviderErrorClass::InvalidRequest, source))?;
    let estimate = serialized.len().div_ceil(3).saturating_add(TOKEN_MARGIN);
    u32::try_from(estimate)
        .map_err(|source| ProviderError::with_source(ProviderErrorClass::InvalidRequest, source))
}

fn request_body(request: &ProviderRequest, siwc: bool) -> Result<Value, ProviderError> {
    openai_tool_names(request.tools())?;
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
                        "name": openai_tool_name(&tool.name),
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
                        "name": openai_tool_name(call.name()),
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

fn openai_tool_name(name: &str) -> String {
    if !name.starts_with("hull_")
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
    {
        return name.to_owned();
    }
    let mut encoded = String::with_capacity(5 + name.len() * 2);
    encoded.push_str("hull_");
    for byte in name.bytes() {
        const HEX: &[u8; 16] = b"0123456789abcdef";
        encoded.push(char::from(HEX[usize::from(byte >> 4)]));
        encoded.push(char::from(HEX[usize::from(byte & 0x0f)]));
    }
    encoded
}

fn openai_tool_names(tools: &[ToolSchema]) -> Result<BTreeMap<String, String>, ProviderError> {
    let mut names = BTreeMap::new();
    for tool in tools {
        if names
            .insert(openai_tool_name(&tool.name), tool.name.clone())
            .is_some()
        {
            return Err(ProviderError::InvalidRequest);
        }
    }
    Ok(names)
}

fn tool_result_text(outcome: &ToolOutcome) -> String {
    match outcome {
        ToolOutcome::Success { content } => content
            .iter()
            .filter_map(|block| match block {
                ContentBlock::Text { text } => Some(text.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n"),
        ToolOutcome::Error { message, .. } => message.clone(),
        ToolOutcome::Denied { reason } | ToolOutcome::Unknown { reason } => reason.clone(),
        ToolOutcome::Cancelled => "Tool call cancelled".to_owned(),
    }
}

async fn checked_response(response: Response) -> Result<Response, ProviderError> {
    let status = response.status();
    if status.is_success() {
        return Ok(response);
    }
    if status.is_redirection() {
        return Err(ProviderError::Protocol);
    }
    let retry_after = response
        .headers()
        .get("retry-after")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| crate::parse_retry_after(value, SystemTime::now()));
    let mut response = response;
    let _ = super::consume_error_body_prefix(&mut response).await;
    Err(match status {
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => ProviderError::Authentication,
        StatusCode::TOO_MANY_REQUESTS => ProviderError::RateLimited { retry_after },
        StatusCode::BAD_REQUEST | StatusCode::NOT_FOUND | StatusCode::UNPROCESSABLE_ENTITY => {
            ProviderError::InvalidRequest
        }
        StatusCode::REQUEST_TIMEOUT | StatusCode::CONFLICT | StatusCode::SERVICE_UNAVAILABLE => {
            ProviderError::Transient
        }
        status if status.is_server_error() => ProviderError::Transient,
        _ => ProviderError::Protocol,
    })
}

fn map_transport_error(error: &reqwest::Error) -> ProviderError {
    if error.is_timeout() || error.is_connect() || error.is_body() {
        ProviderError::Transient
    } else {
        ProviderError::Protocol
    }
}

struct ActiveTool {
    call_id: ProviderCallId,
    name: String,
    arguments: String,
}

struct OpenAiStreamState {
    body: futures_util::stream::BoxStream<'static, Result<Vec<u8>, reqwest::Error>>,
    cancellation: CancellationToken,
    decoder: SseDecoder,
    pending: VecDeque<Result<ProviderEvent, ProviderError>>,
    tools: BTreeMap<u32, ActiveTool>,
    tool_names: BTreeMap<String, String>,
    seen_call_ids: BTreeSet<ProviderCallId>,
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
        let pending = rate_limits
            .into_iter()
            .map(|window| Ok(ProviderEvent::RateLimitWindow(window)))
            .collect();
        Self {
            body: response
                .bytes_stream()
                .map(|result| result.map(|bytes| bytes.to_vec()))
                .boxed(),
            cancellation,
            decoder: SseDecoder::default(),
            pending,
            tools: BTreeMap::new(),
            tool_names,
            seen_call_ids: BTreeSet::new(),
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

            let outcome = {
                let next = self.body.next();
                pin_mut!(next);
                let cancellation_wait = self.cancellation.clone();
                let cancelled = cancellation_wait.cancelled();
                pin_mut!(cancelled);
                match select(cancelled, next).await {
                    Either::Left(_) => None,
                    Either::Right((chunk, _)) => Some(chunk),
                }
            };
            let Some(chunk) = outcome else {
                self.done = true;
                self.pending.clear();
                return Some((Err(ProviderError::Cancelled), self));
            };

            match chunk {
                Some(Ok(chunk)) => {
                    if let Ok(events) = self.decoder.push(&chunk) {
                        for event in events {
                            if let Err(error) = self.consume_event(&event) {
                                self.done = true;
                                self.pending.push_back(Err(error));
                                break;
                            }
                        }
                    } else {
                        self.done = true;
                        self.pending.push_back(Err(ProviderError::Protocol));
                    }
                }
                Some(Err(error)) => {
                    self.done = true;
                    self.pending.push_back(Err(map_transport_error(&error)));
                }
                None => {
                    self.done = true;
                    if self.decoder.finish().is_err() || !self.completed || !self.tools.is_empty() {
                        self.pending.push_back(Err(ProviderError::Protocol));
                    }
                }
            }
        }
    }

    fn consume_event(&mut self, data: &str) -> Result<(), ProviderError> {
        let event: Value = serde_json::from_str(data)
            .map_err(|source| ProviderError::with_source(ProviderErrorClass::Protocol, source))?;
        match event.get("type").and_then(Value::as_str) {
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
                        .and_then(Value::as_u64)
                        .unwrap_or(0);
                    self.usage.cache_write = input_details
                        .and_then(|details| details.get("cache_write_tokens"))
                        .and_then(Value::as_u64)
                        .unwrap_or(0);
                    self.usage.cache_write_details = input_details
                        .and_then(|details| details.get("cache_write_tokens_details"))
                        .map(|details| hull_core::CacheWriteDetails::OpenAi {
                            cache_write_30m: details.get("ttl_30m_tokens").and_then(Value::as_u64),
                            cache_write_12h: details.get("ttl_12h_tokens").and_then(Value::as_u64),
                        });
                }
                self.completed = true;
                self.pending.push_back(Ok(ProviderEvent::Usage(self.usage)));
                if event.get("type").and_then(Value::as_str) == Some("response.incomplete") {
                    self.pending.push_back(Ok(ProviderEvent::Incomplete));
                } else {
                    self.pending.push_back(Ok(ProviderEvent::Completed));
                }
            }
            Some("response.failed" | "error") => {
                return Err(map_api_error(&event));
            }
            Some(_) => {}
            None => return Err(ProviderError::Protocol),
        }
        Ok(())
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
            || item.get("name").and_then(Value::as_str)
                != Some(openai_tool_name(&tool.name).as_str())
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
    event
        .get("output_index")
        .and_then(Value::as_u64)
        .and_then(|value| u32::try_from(value).ok())
        .ok_or(ProviderError::Protocol)
}

fn map_api_error(event: &Value) -> ProviderError {
    let code = event
        .pointer("/response/error/code")
        .or_else(|| event.pointer("/error/code"))
        .and_then(Value::as_str)
        .unwrap_or_default();
    match code {
        "rate_limit_exceeded" => ProviderError::RateLimited { retry_after: None },
        "server_error" | "service_unavailable" => ProviderError::Transient,
        "invalid_api_key" | "authentication_error" => ProviderError::Authentication,
        "invalid_request_error" => ProviderError::InvalidRequest,
        _ => ProviderError::Protocol,
    }
}

#[cfg(test)]
#[path = "openai_tests.rs"]
mod tests;
