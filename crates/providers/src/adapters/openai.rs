use super::{
    AuthError, CredentialSource, OpenAiSiwcSessionManager, Secret,
    shared::{
        WireToolNames, tool_description, tool_parameters, tool_result_images, tool_result_text,
    },
};
use crate::{
    FailureKind, Provider, ProviderError, ProviderFuture, ProviderId, ProviderRequest,
    ProviderSearchResult, ProviderStream, RateLimitWindowKind, Route,
};
use futures_util::StreamExt;
use hull_core::{ContentBlock, Message, Role};
use reqwest::Client;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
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
}

#[derive(Clone)]
pub(super) enum OpenAiCredentials {
    ApiKey(Arc<dyn CredentialSource>),
    Siwc(Arc<OpenAiSiwcSessionManager>),
}

impl OpenAiCredentials {
    async fn resolve_access_token(
        &self,
        credential_ref: &crate::CredentialRef,
    ) -> Result<(Secret, Option<String>), ProviderError> {
        match self {
            Self::ApiKey(source) => source
                .resolve(credential_ref)
                .map(|secret| (secret, None))
                .map_err(AuthError::into_provider_error),
            Self::Siwc(sessions) => sessions
                .valid_access_token(credential_ref)
                .await
                .map_err(|source| {
                    source
                        .temporary_provider_error()
                        .unwrap_or_else(|| match source {
                            super::OAuthError::Refused { status, code } => {
                                ProviderError::oauth_refresh_error(status, code.map(str::to_owned))
                            }
                            source => {
                                ProviderError::with_source(FailureKind::Authentication, source)
                            }
                        })
                })?
                .ok_or(ProviderError::MissingOAuthProfile),
        }
    }
}

const DEFAULT_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const DEFAULT_IDLE_TIMEOUT: Duration =
    Duration::from_secs(crate::route_config::MEASURED_STREAM_IDLE_TIMEOUT_SECONDS);
const CODEX_RESPONSES_URL: &str = "https://chatgpt.com/backend-api/codex/responses";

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
        Self::with_optional_timeouts(
            provider_id,
            base_url,
            OpenAiCredentials::ApiKey(credentials),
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
        Self::with_optional_timeouts(
            provider_id,
            base_url,
            OpenAiCredentials::ApiKey(credentials),
            connect_timeout,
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

    fn with_optional_timeouts(
        provider_id: ProviderId,
        base_url: impl Into<String>,
        credentials: OpenAiCredentials,
        connect_timeout: Duration,
        idle_timeout: Option<Duration>,
    ) -> Self {
        Self {
            // Client construction can fail while initializing the TLS backend. Keep adapter
            // creation infallible, then report the redacted failure from provider operations.
            client: super::provider_client(connect_timeout, idle_timeout, None),
            provider_id,
            base_url: base_url.into().trim_end_matches('/').to_owned(),
            credentials,
        }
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

    /// Keeps the account-bound stream and search routes on the same Codex endpoint.
    pub(super) fn responses_request(
        &self,
        client: &Client,
        secret: &Secret,
        account: Option<String>,
        body: &Value,
    ) -> Result<reqwest::RequestBuilder, ProviderError> {
        let codex = matches!(&self.credentials, OpenAiCredentials::Siwc(_));
        let url = if codex {
            CODEX_RESPONSES_URL.to_owned()
        } else {
            self.responses_url()
        };
        let mut request = client
            .post(url)
            .bearer_auth(secret.expose())
            .header("content-type", "application/json");
        if codex {
            request = request
                .header(
                    "chatgpt-account-id",
                    account.ok_or(ProviderError::CodexAccountUnavailable)?,
                )
                .header("originator", "codex_cli_rs")
                .header("openai-beta", "responses=experimental");
            // The ChatGPT backend routes by session, as Codex sends it. The conversation's
            // cache key is that session, so its requests reach the machine holding the cache.
            if let Some(key) = body.get("prompt_cache_key").and_then(Value::as_str) {
                request = request.header("session_id", key);
            }
            if body.get("stream").and_then(Value::as_bool) == Some(true) {
                request = request.header("accept", "text/event-stream");
            }
        }
        Ok(request.json(body))
    }
}

async fn list_openai_models(
    client: &Client,
    base_url: &str,
    codex: Option<(&str, Option<&str>)>,
    secret: &Secret,
    cancellation: &CancellationToken,
) -> Result<crate::ProviderModelList, ProviderError> {
    if let Some((url, account)) = codex {
        return super::model_list::list_codex_models(client, url, secret, account, cancellation)
            .await;
    }
    let base_url = if base_url.ends_with("/v1") {
        base_url.to_owned()
    } else {
        format!("{base_url}/v1")
    };
    super::model_list::list_compatible_models(client, &base_url, Some(secret), false, cancellation)
        .await
}

impl Provider for OpenAiAdapter {
    fn request_output_limit(
        &self,
        configured: Option<u32>,
        _model_max_output_tokens: Option<u32>,
    ) -> Option<u32> {
        if matches!(&self.credentials, OpenAiCredentials::Siwc(_)) {
            None
        } else {
            configured
        }
    }

    fn image_limits(&self, _route: &Route, _image_count: usize) -> Option<crate::ImageLimits> {
        Some(crate::ImageLimits::OPENAI)
    }

    fn system_instructions_too_long(&self, messages: &[Message]) -> bool {
        matches!(&self.credentials, OpenAiCredentials::Siwc(_))
            && system_instructions(messages).chars().count() > SIWC_INSTRUCTIONS_LIMIT
    }

    fn list_models(
        &self,
        route: &Route,
        cancellation: CancellationToken,
    ) -> ProviderFuture<'_, Result<crate::ProviderModelList, ProviderError>> {
        let client = self.client.clone();
        let provider_id = self.provider_id.clone();
        let base_url = self.base_url.clone();
        let credentials = self.credentials.clone();
        let route = route.clone();
        Box::pin(async move {
            if route.provider != provider_id || route.endpoint().trim_end_matches('/') != base_url {
                return Err(ProviderError::UnsupportedCapability);
            }
            if cancellation.is_cancelled() {
                return Err(ProviderError::Cancelled);
            }
            let credential_ref = route
                .credential
                .as_ref()
                .ok_or(ProviderError::Authentication)?;
            let (secret, account) = credentials.resolve_access_token(credential_ref).await?;
            if base_url == crate::DEFAULT_OPENROUTER_API_ENDPOINT {
                return super::model_list::list_compatible_models(
                    &client?,
                    &base_url,
                    Some(&secret),
                    true,
                    &cancellation,
                )
                .await;
            }
            let codex = matches!(credentials, OpenAiCredentials::Siwc(_)).then_some((
                "https://chatgpt.com/backend-api/codex/models?client_version=0.166.0",
                account.as_deref(),
            ));
            list_openai_models(&client?, &base_url, codex, &secret, &cancellation).await
        })
    }

    fn native_web_search_provider(&self, route: &Route) -> Option<&'static str> {
        (route.provider == self.provider_id
            && route.endpoint().trim_end_matches('/') == self.base_url
            && self.base_url == "https://api.openai.com/v1"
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
                || base_url != "https://api.openai.com/v1"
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
            let (secret, account) = credentials.resolve_access_token(credential_ref).await?;
            let siwc = matches!(&credentials, OpenAiCredentials::Siwc(_));
            let mut body = json!({
                "model": route.model,
                "input": format!("Search the web once for sources matching this query. For each source, return a very short AI-generated summary linked with a citation, and no general answer: {query}"),
                "tools": [{"type": "web_search", "search_context_size": "low"}],
                "tool_choice": "required",
                "include": ["web_search_call.action.sources"],
                "max_output_tokens": 256,
                "max_tool_calls": 1,
                "store": false,
            });
            if siwc {
                body["instructions"] = json!("You are a helpful assistant.");
                body["stream"] = json!(true);
                body["input"] = json!([{ "role": "user", "content": [{
                    "type": "input_text", "text": body["input"]
                }] }]);
                if let Some(fields) = body.as_object_mut() {
                    fields.remove("max_output_tokens");
                    fields.remove("max_tool_calls");
                }
            }
            let request = self.responses_request(&client, &secret, account, &body)?;
            let response = super::shared::send_cancellable(request, &cancellation).await?;
            let response =
                super::shared::checked_response(response, &cancellation, Some(secret.expose()))
                    .await?;
            let value = if siwc {
                codex_search_response(response, cancellation).await?
            } else {
                super::shared::response_json_bounded(response, &cancellation).await?
            };
            parse_openai_native_results(&value, max_results)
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
                || !crate::model_info_for("openai", &request.route().model)
                    .is_some_and(|info| info.exact_token_count)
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
            if !matches!(&credentials, OpenAiCredentials::ApiKey(_)) {
                return Err(ProviderError::UnsupportedCapability);
            }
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
            let (secret, _) = credentials.resolve_access_token(credential_ref).await?;
            let request = client
                .post(url)
                .bearer_auth(secret.expose())
                .header("content-type", "application/json")
                .json(&body);
            drop(body);
            let response = super::shared::send_cancellable(request, &cancellation).await?;
            let response =
                super::shared::checked_response(response, &cancellation, Some(secret.expose()))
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
            let value: Value = serde_json::from_slice(&bytes)
                .map_err(|source| ProviderError::with_source(FailureKind::Other, source))?;
            parse_input_token_count(&value)
        })
    }

    fn stream(
        &self,
        request: ProviderRequest,
        cancellation: CancellationToken,
    ) -> ProviderFuture<'_, Result<ProviderStream, ProviderError>> {
        let client = self.client.clone();
        let provider_id = self.provider_id.clone();
        let base_url = self.base_url.clone();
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
            let tool_names = WireToolNames::new(request.tools())?;
            let credential_ref = request
                .route()
                .credential
                .as_ref()
                .ok_or(ProviderError::Authentication)?;
            let siwc = matches!(&credentials, OpenAiCredentials::Siwc(_));
            let (secret, account) = credentials.resolve_access_token(credential_ref).await?;
            let mut body = request_body(&request, siwc)?;
            body["store"] = json!(false);
            body["include"] = json!(["reasoning.encrypted_content"]);
            let request = self.responses_request(&client, &secret, account, &body)?;
            // The request holds the serialized body; the JSON tree is not needed while it waits.
            drop(body);
            let response = super::shared::send_cancellable(request, &cancellation).await?;
            let response =
                super::shared::checked_response(response, &cancellation, Some(secret.expose()))
                    .await?;
            let rate_limits = if siwc {
                crate::rate_limit::openai_windows(response.headers(), SystemTime::now())
            } else {
                Vec::new()
            };
            let state =
                OpenAiStreamState::new(response, cancellation, tool_names, rate_limits, secret);
            let stream =
                futures_util::stream::unfold(
                    state,
                    |state| async move { state.next_event().await },
                );
            Ok(Box::pin(stream) as ProviderStream)
        })
    }
}

fn parse_openai_native_results(
    value: &Value,
    max_results: usize,
) -> Result<Vec<ProviderSearchResult>, ProviderError> {
    if value
        .pointer("/output")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|item| item.get("type").and_then(Value::as_str) == Some("message"))
        .flat_map(|item| {
            item.get("content")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
        })
        .any(|content| content.get("type").and_then(Value::as_str) == Some("refusal"))
    {
        return Err(ProviderError::Refused);
    }
    let mut results = openai_citations(value, max_results);
    let mut seen_urls = results
        .iter()
        .map(|result| result.url.clone())
        .collect::<BTreeSet<_>>();
    for result in value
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
    {
        let Some(url) = result.get("url").and_then(Value::as_str) else {
            continue;
        };
        if !safe_web_url(url) {
            continue;
        }
        let title = result
            .get("title")
            .and_then(Value::as_str)
            .filter(|title| !title.trim().is_empty())
            .unwrap_or(url);
        if !seen_urls.insert(url.to_owned()) {
            continue;
        }
        let snippet = result
            .get("snippet")
            .or_else(|| result.get("description"))
            .and_then(Value::as_str)
            .filter(|snippet| !snippet.trim().is_empty())
            .map(str::to_owned)
            .unwrap_or_default();
        results.push(ProviderSearchResult {
            title: title.to_owned(),
            url: url.to_owned(),
            snippet,
        });
        if results.len() == max_results {
            break;
        }
    }
    Ok(results)
}

fn openai_citations(value: &Value, max_results: usize) -> Vec<ProviderSearchResult> {
    let mut citations = Vec::new();
    let mut seen_urls = BTreeSet::new();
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
        for annotation in content
            .get("annotations")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter(|annotation| {
                annotation.get("type").and_then(Value::as_str) == Some("url_citation")
            })
        {
            let (Some(url), Some(title)) = (
                annotation.get("url").and_then(Value::as_str),
                annotation.get("title").and_then(Value::as_str),
            ) else {
                continue;
            };
            if !safe_web_url(url) {
                continue;
            }
            let excerpt = content
                .get("text")
                .and_then(Value::as_str)
                .and_then(|text| {
                    let start = annotation.get("start_index").and_then(Value::as_u64)?;
                    let end = annotation.get("end_index").and_then(Value::as_u64)?;
                    let length = end.saturating_sub(start);
                    let (Ok(start), Ok(length)) = (usize::try_from(start), usize::try_from(length))
                    else {
                        return None;
                    };
                    let excerpt: String = text.chars().skip(start).take(length).collect();
                    // A citation range can cover just the rendered link, without any prose.
                    let body = excerpt.trim().trim_end_matches(['.', ',']);
                    let body = body
                        .strip_prefix('(')
                        .and_then(|s| s.strip_suffix(')'))
                        .unwrap_or(body)
                        .trim();
                    let link_only = body
                        .strip_prefix('[')
                        .and_then(|link| link.strip_suffix(')'))
                        .and_then(|link| link.split_once("]("))
                        .is_some_and(|(_, target)| {
                            !target.contains(char::is_whitespace) && safe_web_url(target)
                        });
                    (!body.is_empty() && !link_only && body != url).then_some(excerpt)
                });
            if !title.trim().is_empty() && seen_urls.insert(url.to_owned()) {
                citations.push(ProviderSearchResult {
                    title: title.to_owned(),
                    url: url.to_owned(),
                    snippet: excerpt
                        .map(|excerpt| format!("AI-generated summary: {excerpt}"))
                        .unwrap_or_default(),
                });
                if citations.len() == max_results {
                    return citations;
                }
            }
        }
    }
    citations
}

fn safe_web_url(url: &str) -> bool {
    url::Url::parse(url).is_ok_and(|parsed| {
        matches!(parsed.scheme(), "http" | "https")
            && parsed.host_str().is_some()
            && parsed.username().is_empty()
            && parsed.password().is_none()
    })
}

#[cfg(test)]
mod native_search_tests {
    use super::parse_openai_native_results;
    use serde_json::json;

    #[test]
    fn native_search_refusal_is_not_an_empty_result() {
        let response = json!({"output": [{"type": "message", "content": [
            {"type": "refusal", "refusal": "Cannot help with that."}
        ]}]});
        assert!(matches!(
            parse_openai_native_results(&response, 8),
            Err(crate::ProviderError::Refused)
        ));
    }

    #[test]
    fn native_citations_precede_url_only_consulted_sources() {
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

        let results = parse_openai_native_results(&response, 2).unwrap();

        assert_eq!(results.len(), 2);
        assert_eq!(results[0].title, "First");
        assert_eq!(results[0].url, "https://example.com/1");
        assert_eq!(results[0].snippet, "AI-generated summary: One summary");
        assert_eq!(results[1].title, "https://example.com/2");
        assert_eq!(results[1].snippet, "");
    }

    #[test]
    fn native_search_does_not_label_a_link_as_a_summary() {
        for (text, expected) in [
            (
                "([example.com](https://example.com/?utm_source=openai))",
                "",
            ),
            ("https://example.com/", ""),
            (
                "Useful detail ([source](https://example.com/))",
                "AI-generated summary: Useful detail ([source](https://example.com/))",
            ),
        ] {
            let response = json!({"output": [{"type": "message", "content": [{
                "text": text,
                "annotations": [{"type": "url_citation", "url": "https://example.com/", "title": "Example", "start_index": 0, "end_index": text.len()}]
            }]}]});
            let results = parse_openai_native_results(&response, 1).unwrap();
            assert_eq!(results[0].url, "https://example.com/");
            assert_eq!(results[0].snippet, expected);
        }
    }

    #[test]
    fn native_citations_and_sources_without_prose_are_preserved() {
        let response = json!({
            "output": [{
                "type": "web_search_call",
                "action": {"type": "search", "sources": [
                    {"type": "url", "url": "https://example.com/source"},
                    {"type": "url", "url": "https://example.com/citation"},
                    {"type": "url", "url": "https://example.com/source"}
                ]}
            }, {
                "type": "message",
                "content": [{
                    "annotations": [{
                        "type": "url_citation",
                        "url": "https://example.com/citation",
                        "title": "Citation",
                        "start_index": 0,
                        "end_index": 0
                    }]
                }]
            }]
        });

        let results = parse_openai_native_results(&response, 3).unwrap();

        assert_eq!(results.len(), 2);
        assert_eq!(results[0].url, "https://example.com/citation");
        assert_eq!(results[0].title, "Citation");
        assert_eq!(results[0].snippet, "");
        assert_eq!(results[1].url, "https://example.com/source");
        assert_eq!(results[1].title, "https://example.com/source");
        assert_eq!(results[1].snippet, "");
    }
}

fn parse_input_token_count(value: &Value) -> Result<u32, ProviderError> {
    let count = value
        .get("input_tokens")
        .and_then(Value::as_u64)
        .ok_or(ProviderError::Protocol)?;
    response_u32(count)
}

fn response_u32(value: u64) -> Result<u32, ProviderError> {
    u32::try_from(value).map_err(|source| ProviderError::with_source(FailureKind::Other, source))
}

mod request;
use request::{request_body, system_instructions};

/// ChatGPT sign-in rejects (HTTP 400) a request whose `instructions` exceed this many characters.
/// Measured live: about 1.04 MB of ASCII is refused, the same bytes of Cyrillic are accepted.
const SIWC_INSTRUCTIONS_LIMIT: usize = 1024 * 1024;

mod stream;
use stream::{OpenAiStreamState, codex_search_response};

#[cfg(test)]
mod tests;
