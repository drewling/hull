use super::{
    AnthropicOAuthSessionManager, AuthError, CredentialSource, Secret,
    anthropic_oauth::{API_BASE_URL, HULL_USER_AGENT},
    shared::{
        WireToolNames, tool_description, tool_parameters, tool_result_images, tool_result_text,
    },
};
use crate::{
    CredentialRef, FailureKind, ImageLimits, Provider, ProviderError, ProviderFuture, ProviderId,
    ProviderRequest, ProviderSearchResult, ProviderStream, RateLimitWindowKind, Route,
};
use base64::Engine as _;
use hull_core::{ContentBlock, Role, ToolOutcome};
use reqwest::{Client, Response};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap},
    sync::Arc,
    time::{Duration, SystemTime},
};
use tokio_util::sync::CancellationToken;

mod model_list;
mod stream;
#[cfg(test)]
mod tests;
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
const OAUTH_BETA_HEADERS: &str = "oauth-2025-04-20,interleaved-thinking-2025-05-14,context-management-2025-06-27,prompt-caching-scope-2026-01-05,effort-2025-11-24";
/// Request shape learned from jcode (crates/jcode-provider-anthropic/src/lib.rs).
const SUBSCRIPTION_BILLING_HEADER: &str =
    "x-anthropic-billing-header: cc_version=2.1.280; cc_entrypoint=sdk-cli; cch=33f85;";

/// Subscription requests lead with the billing marker as the first system block.
fn prepend_subscription_billing_header(body: &mut Value) {
    let block = json!({"type":"text", "text": SUBSCRIPTION_BILLING_HEADER});
    match body.get_mut("system").and_then(Value::as_array_mut) {
        Some(system) => system.insert(0, block),
        None => body["system"] = json!([block]),
    }
}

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
                .map_err(|error| ProviderError::with_source(FailureKind::Transient, error)),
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

    /// The one authenticated POST to the Messages API: credential, headers, subscription billing
    /// block and HTTP error mapping. Returns the response and whether it used the subscription.
    async fn authorized_post(
        &self,
        path: &str,
        credential_ref: &CredentialRef,
        mut body: Value,
        cancellation: &CancellationToken,
    ) -> Result<(Response, bool, Secret), ProviderError> {
        let client = self.client.as_ref().map_err(ProviderError::clone)?;
        let (secret, oauth) = match &self.credentials {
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
                        ProviderError::with_source(FailureKind::Authentication, source)
                    })?,
                true,
            ),
        };
        if oauth {
            prepend_subscription_billing_header(&mut body);
        }
        let request = client
            .post(Self::endpoint_url(&self.base_url, path, oauth))
            .header("anthropic-version", "2023-06-01")
            .header("content-type", "application/json");
        let request = if oauth {
            request
                .header("authorization", format!("Bearer {}", secret.expose()))
                .header("anthropic-beta", OAUTH_BETA_HEADERS)
        } else {
            request.header("x-api-key", secret.expose())
        };
        let request = request.json(&body);
        // The request holds the serialized body; the JSON tree is not needed while it waits.
        drop(body);
        let response = super::shared::send_cancellable(request, cancellation).await?;
        let response =
            super::shared::checked_response(response, cancellation, Some(secret.expose())).await?;
        Ok((response, oauth, secret))
    }

    fn endpoint_url(base_url: &str, path: &str, oauth: bool) -> String {
        let base_url = base_url.trim_end_matches('/');
        let url = if base_url.ends_with("/v1") {
            format!("{base_url}/{path}")
        } else {
            format!("{base_url}/v1/{path}")
        };
        if oauth {
            format!("{url}?beta=true")
        } else {
            url
        }
    }
}

impl Provider for AnthropicAdapter {
    fn image_limits(&self, _route: &Route, image_count: usize) -> Option<ImageLimits> {
        Some(ImageLimits::claude(image_count))
    }

    fn list_models(
        &self,
        route: &Route,
        cancellation: CancellationToken,
    ) -> ProviderFuture<'_, Result<crate::ProviderModelList, ProviderError>> {
        Box::pin(model_list::list_models(self, route.clone(), cancellation))
    }

    fn native_web_search_provider(&self, route: &Route) -> Option<&'static str> {
        (route.provider == self.provider_id
            && route.endpoint().trim_end_matches('/') == self.base_url
            && self.base_url == API_BASE_URL.trim_end_matches('/')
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
        let route = route.clone();
        let query = query.to_owned();
        Box::pin(async move {
            if cancellation.is_cancelled() {
                return Err(ProviderError::Cancelled);
            }
            if route.provider != self.provider_id
                || route.endpoint().trim_end_matches('/') != self.base_url
                || self.base_url != API_BASE_URL.trim_end_matches('/')
                || !(1..=20).contains(&max_results)
                || query.trim().is_empty()
                || query.len() > 512
            {
                return Err(ProviderError::UnsupportedCapability);
            }
            let credential_ref = route
                .credential
                .as_ref()
                .ok_or(ProviderError::Authentication)?;
            let body = json!({
                "model": route.model,
                "max_tokens": 256,
                "messages": [{"role": "user", "content": format!("Search the web once for sources matching this query. For each source, return its short cited text as a snippet, without a general answer: {query}")}],
                "tools": [{
                    "type": "web_search_20250305",
                    "name": "web_search",
                    "max_uses": 1,
                    "allowed_callers": ["direct"]
                }]
            });
            let (response, _, _) = self
                .authorized_post("messages", credential_ref, body, &cancellation)
                .await?;
            let value = super::shared::response_json_bounded(response, &cancellation).await?;
            parse_anthropic_native_results(&value, max_results)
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
        Box::pin(async move {
            if cancellation.is_cancelled() {
                return Err(ProviderError::Cancelled);
            }
            let route = request.route();
            if route.provider != self.provider_id
                || route.endpoint().trim_end_matches('/') != self.base_url
            {
                return Err(ProviderError::UnsupportedCapability);
            }
            let credential_ref = route
                .credential
                .as_ref()
                .ok_or(ProviderError::Authentication)?;
            let mut body = request_body(&request)?;
            {
                let body = body.as_object_mut().ok_or(ProviderError::InvalidRequest)?;
                body.remove("max_tokens");
                body.remove("stream");
            }
            let (response, _, _) = self
                .authorized_post("messages/count_tokens", credential_ref, body, &cancellation)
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
        Box::pin(async move {
            if cancellation.is_cancelled() {
                return Err(ProviderError::Cancelled);
            }
            let route = request.route();
            if route.provider != self.provider_id
                || route.endpoint().trim_end_matches('/') != self.base_url
            {
                return Err(ProviderError::InvalidRequest);
            }
            let tool_names = WireToolNames::new(request.tools())?;
            let credential_ref = route
                .credential
                .as_ref()
                .ok_or(ProviderError::Authentication)?;
            let max_output_tokens = effective_max_output_tokens(&request);
            let body = request_body(&request)?;
            let (response, oauth, secret) = self
                .authorized_post("messages", credential_ref, body, &cancellation)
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
                secret,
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

fn parse_anthropic_native_results(
    value: &Value,
    max_results: usize,
) -> Result<Vec<ProviderSearchResult>, ProviderError> {
    if value.get("stop_reason").and_then(Value::as_str) == Some("refusal") {
        return Err(ProviderError::Refused);
    }
    if let Some(error) = anthropic_web_search_error(value) {
        return Err(error);
    }
    let cited_snippets = anthropic_cited_snippets(value);
    Ok(value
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
                .or_else(|| cited_snippets.get(url).map(String::as_str))
                .unwrap_or_default();
            Some(ProviderSearchResult {
                title: title.to_owned(),
                url: url.to_owned(),
                snippet: snippet.to_owned(),
            })
        })
        .take(max_results)
        .collect())
}

fn anthropic_web_search_error(value: &Value) -> Option<ProviderError> {
    let error = value
        .get("content")
        .and_then(Value::as_array)?
        .iter()
        .filter(|block| block.get("type").and_then(Value::as_str) == Some("web_search_tool_result"))
        .find_map(|block| {
            let content = block.get("content")?;
            (content.get("type").and_then(Value::as_str) == Some("web_search_tool_result_error"))
                .then_some(content)
                .or_else(|| {
                    content.as_array()?.iter().find(|result| {
                        result.get("type").and_then(Value::as_str)
                            == Some("web_search_tool_result_error")
                    })
                })
        })?;
    let code = error
        .get("error_code")
        .and_then(Value::as_str)
        .unwrap_or_default();
    Some(if code == "too_many_requests" {
        ProviderError::RateLimited { retry_after: None }
    } else if matches!(
        code,
        "invalid_tool_input" | "max_uses_exceeded" | "query_too_long" | "request_too_large"
    ) {
        ProviderError::InvalidRequest
    } else if code == "unavailable" {
        ProviderError::Transient
    } else {
        ProviderError::Protocol
    })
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
    let names = WireToolNames::new(request.tools())?;
    let mut system = Vec::new();
    let mut messages = Vec::new();
    let mut provider_call_ids = HashMap::new();

    for message in request.messages() {
        if message.role() == Role::System {
            for block in message.content() {
                match block {
                    ContentBlock::Text { text } => system.push(json!({"type":"text", "text":text})),
                    ContentBlock::Image { .. } => return Err(ProviderError::UnsupportedCapability),
                    ContentBlock::File { .. } => return Err(ProviderError::UnsupportedFile),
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
                ContentBlock::Image { artifact } => {
                    if message.role() != Role::User {
                        return Err(ProviderError::UnsupportedCapability);
                    }
                    let (media_type, bytes) = request.image(artifact)?;
                    content.push(json!({"type":"image", "source": {
                        "type":"base64", "media_type":media_type,
                        "data":base64::engine::general_purpose::STANDARD.encode(bytes)
                    }}));
                }
                ContentBlock::File { artifact, name } => {
                    if message.role() != Role::User {
                        return Err(ProviderError::UnsupportedFile);
                    }
                    if let Some(path) = request.local_file_path(artifact) {
                        content.push(json!({"type":"text", "text":format!("Attached file {name} is available locally at {}. Use project.read_file for the relevant pages or byte ranges.", path.display())}));
                        continue;
                    }
                    let bytes = request.file(artifact)?;
                    if !bytes.starts_with(b"%PDF-") {
                        let text = ProviderRequest::file_text(bytes, name)
                            .ok_or(ProviderError::UnsupportedFile)?;
                        content.push(json!({"type":"text", "text":text}));
                        continue;
                    }
                    content.push(json!({"type":"document", "title":name, "source": {
                        "type":"base64", "media_type":"application/pdf",
                        "data":base64::engine::general_purpose::STANDARD.encode(bytes)
                    }}));
                }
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
                        "name":call.provider_wire_name().map_or_else(|| names.wire(call.name()), str::to_owned),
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
                    let mut output =
                        vec![json!({"type":"text", "text":tool_result_text(result.outcome())})];
                    for artifact in tool_result_images(result.outcome()) {
                        let (media_type, bytes) = request.image(artifact)?;
                        output.push(json!({"type":"image", "source": {
                            "type":"base64", "media_type":media_type,
                            "data":base64::engine::general_purpose::STANDARD.encode(bytes)
                        }}));
                    }
                    let output = if output.len() == 1 {
                        output[0]["text"].clone()
                    } else {
                        json!(output)
                    };
                    content.push(json!({
                        "type":"tool_result",
                        "tool_use_id":id,
                        "content":output,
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
            Role::HookNote => return Err(ProviderError::Protocol),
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
    if shares_thinking_summary(&request.route().model) {
        body["thinking"] = json!({ "type": "adaptive", "display": "summarized" });
    }
    if let Some(effort) = request.effort() {
        body["output_config"] = json!({ "effort": effort.as_str() });
    }
    // Pin the stable prefix (tools, then system) independent of the moving tail breakpoint.
    // Three breakpoints in total, within the API limit of four. The pins last an hour: every
    // seat shares the tools, so a seat that waits past five minutes, or a new one, still reads
    // them. A longer lifetime must come before the tail's five minutes, which it does.
    let pin = json!({ "type": "ephemeral", "ttl": "1h" });
    if let Some(last) = system.last_mut() {
        last["cache_control"] = pin.clone();
        body["system"] = Value::Array(system);
    }
    if !request.tools().is_empty() {
        let mut tools = request
            .tools()
            .iter()
            .map(|tool| {
                json!({
                    "name":names.wire(&tool.name),
                    "description":tool_description(tool),
                    "input_schema":tool_parameters(tool),
                })
            })
            .collect::<Vec<_>>();
        if let Some(last) = tools.last_mut() {
            last["cache_control"] = pin;
        }
        body["tools"] = Value::Array(tools);
    }
    Ok(body)
}

/// Claude 5 models think by default but return no readable summary unless asked. Older models
/// need a token budget for thinking and are left as they are.
fn shares_thinking_summary(model: &str) -> bool {
    model
        .strip_prefix("claude-")
        .and_then(|rest| rest.split('-').find(|part| part.parse::<u32>().is_ok()))
        .and_then(|major| major.parse::<u32>().ok())
        .is_some_and(|major| major >= 5)
}

fn effective_max_output_tokens(request: &ProviderRequest) -> u32 {
    request.max_output_tokens().unwrap_or_else(|| {
        crate::model_info(&request.route().model).map_or(4096, |info| info.max_output_tokens)
    })
}

#[cfg(test)]
mod native_search_tests {
    use super::parse_anthropic_native_results;

    #[test]
    fn native_search_refusal_is_not_an_empty_result() {
        let response = serde_json::json!({"stop_reason": "refusal", "content": []});
        assert!(matches!(
            parse_anthropic_native_results(&response, 8),
            Err(crate::ProviderError::Refused)
        ));
    }
    use serde_json::json;

    #[test]
    fn native_sources_without_snippets_are_preserved() {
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

        let results = parse_anthropic_native_results(&response, 2).unwrap();

        assert_eq!(results.len(), 2);
        assert_eq!(results[0].title, "First");
        assert_eq!(results[0].url, "https://example.com/1");
        assert_eq!(results[0].snippet, "A short cited excerpt.");
        assert_eq!(results[1].snippet, "");
    }

    #[test]
    fn native_search_tool_rate_limit_is_not_empty_results() {
        let response = json!({"content": [{
            "type": "web_search_tool_result",
            "content": {
                "type": "web_search_tool_result_error",
                "error_code": "too_many_requests"
            }
        }]});

        assert!(matches!(
            parse_anthropic_native_results(&response, 8),
            Err(crate::ProviderError::RateLimited { .. })
        ));
    }
}
