//! Shared HTTP, SSE, and tool-call mechanics for the `OpenAI` and Anthropic wire adapters.

use std::{
    collections::{BTreeMap, VecDeque},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant, SystemTime},
};

use base64::Engine as _;
use bytes::Bytes;
use futures_util::{
    StreamExt,
    future::{Either, select},
    pin_mut,
    stream::BoxStream,
};
use reqwest::{RequestBuilder, Response, StatusCode};
use serde_json::Value;
use sha2::{Digest, Sha256};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::{FailureKind, ProviderError, ProviderEvent, SseDecoder};
use hull_core::{ContentBlock, ToolOutcome, ToolSchema};

const MAX_ERROR_BODY_BYTES: usize = 8 * 1024;
pub(crate) const MAX_PROVIDER_RESPONSE_BYTES: usize = 1024 * 1024;
const MAX_PROVIDER_TOOL_NAME_BYTES: usize = 64;

/// Timing information retained only for the lifetime of a provider response.
///
/// The request identifier is accepted only from an exact, first-party HTTPS provider endpoint.
/// Configurable endpoints keep the local call ID but never emit a response header as an ID.
#[derive(Clone)]
struct ProviderCallLog {
    call_id: String,
    started_at: Instant,
    headers_at: Instant,
    request_id: Option<String>,
    request_id_candidate: Option<String>,
    protocol: Option<&'static str>,
    first_event_seen: bool,
}

impl ProviderCallLog {
    fn response_headers(started_at: Instant, call_id: String, response: &Response) -> Self {
        Self {
            call_id,
            started_at,
            headers_at: Instant::now(),
            request_id: None,
            request_id_candidate: provider_request_id(response),
            protocol: response_protocol(response.version()),
            first_event_seen: false,
        }
    }

    fn log_response_headers(&mut self, secret: Option<&str>) {
        self.request_id = self
            .request_id_candidate
            .take()
            .filter(|id| safe_provider_request_id(id, secret));
        tracing::info!(name: "hull.timing.provider_response_headers",
            provider_call_id = self.call_id,
            request_id = self.request_id.as_deref(),
            protocol = self.protocol,
            elapsed_ms = self.headers_at.duration_since(self.started_at).as_millis(),
            "provider response headers received"
        );
    }

    fn first_event(&mut self) {
        if self.first_event_seen {
            return;
        }
        self.first_event_seen = true;
        tracing::info!(name: "hull.timing.provider_first_event",
            provider_call_id = self.call_id,
            request_id = self.request_id.as_deref(),
            protocol = self.protocol,
            elapsed_ms = self.started_at.elapsed().as_millis(),
            response_to_first_event_ms = self.headers_at.elapsed().as_millis() as u64,
            "provider first stream event received"
        );
    }
}

/// A short opaque identifier, safe to log, that does not echo the request's secret.
pub(crate) fn safe_provider_request_id(value: &str, secret: Option<&str>) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
        && secret.is_none_or(|secret| secret.is_empty() || !value.contains(secret))
}

fn response_protocol(version: reqwest::Version) -> Option<&'static str> {
    match version {
        reqwest::Version::HTTP_09 => Some("HTTP/0.9"),
        reqwest::Version::HTTP_10 => Some("HTTP/1.0"),
        reqwest::Version::HTTP_11 => Some("HTTP/1.1"),
        reqwest::Version::HTTP_2 => Some("HTTP/2"),
        reqwest::Version::HTTP_3 => Some("HTTP/3"),
        _ => None,
    }
}

fn trusted_provider_endpoint(url: &reqwest::Url) -> bool {
    url.scheme() == "https"
        && matches!(
            url.host_str(),
            Some("api.anthropic.com" | "api.openai.com" | "chatgpt.com")
        )
}

fn provider_request_id(response: &Response) -> Option<String> {
    if !trusted_provider_endpoint(response.url()) {
        return None;
    }
    // Anthropic uses request-id; OpenAI uses x-request-id.
    ["request-id", "x-request-id"].into_iter().find_map(|name| {
        let value = response.headers().get(name)?.to_str().ok()?;
        safe_provider_request_id(value, None).then(|| value.to_owned())
    })
}

pub(super) fn parse_scope_tokens(scopes: &str) -> Vec<String> {
    scopes.split_ascii_whitespace().map(str::to_owned).collect()
}

/// Provider-safe tool names for one request. `.` becomes `__` so `project.create_seat` is sent as
/// `project__create_seat`; names that cannot stay readable, or would collide, get a hash suffix.
pub(super) struct WireToolNames {
    /// Wire name to Hull tool name.
    by_wire: BTreeMap<String, String>,
}

impl WireToolNames {
    pub(super) fn new(tools: &[ToolSchema]) -> Result<Self, ProviderError> {
        let readable = tools
            .iter()
            .map(|tool| (tool.name.as_str(), readable_wire_name(&tool.name)))
            .collect::<Vec<_>>();
        let mut by_wire = BTreeMap::new();
        for (name, wire) in &readable {
            let collides = readable
                .iter()
                .any(|(other, other_wire)| other != name && other_wire == wire);
            let wire = if collides && wire != name {
                hashed_wire_name(name)
            } else {
                wire.clone()
            };
            if by_wire.insert(wire, (*name).to_owned()).is_some() {
                return Err(ProviderError::InvalidRequest);
            }
        }
        Ok(Self { by_wire })
    }

    /// The Hull tool name behind a name the provider called.
    pub(super) fn get(&self, wire: &str) -> Option<&String> {
        self.by_wire.get(wire)
    }

    /// The name to send for a Hull tool, including one no longer in the request's tool list.
    pub(super) fn wire(&self, name: &str) -> String {
        self.by_wire
            .iter()
            .find_map(|(wire, original)| (original == name).then(|| wire.clone()))
            .unwrap_or_else(|| readable_wire_name(name))
    }
}

fn readable_wire_name(name: &str) -> String {
    let valid = |byte: u8| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-');
    if name.len() <= MAX_PROVIDER_TOOL_NAME_BYTES && name.bytes().all(valid) {
        return name.to_owned();
    }
    let dotted = !name.contains("__")
        && name.bytes().all(|byte| valid(byte) || byte == b'.')
        && !name.starts_with('.')
        && !name.ends_with('.')
        && !name.contains("..");
    let readable = name.replace('.', "__");
    if dotted && readable.len() <= MAX_PROVIDER_TOOL_NAME_BYTES {
        readable
    } else {
        hashed_wire_name(name)
    }
}

fn hashed_wire_name(name: &str) -> String {
    const HASH_HEX_BYTES: usize = 4;
    let mut readable = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '_' | '-') {
                c
            } else {
                '_'
            }
        })
        .collect::<String>();
    readable.truncate(MAX_PROVIDER_TOOL_NAME_BYTES - 1 - HASH_HEX_BYTES * 2);
    let digest = Sha256::digest(name.as_bytes());
    for byte in &digest[..HASH_HEX_BYTES] {
        push_hex_byte(&mut readable, *byte);
    }
    readable.insert(readable.len() - HASH_HEX_BYTES * 2, '_');
    readable
}

fn push_hex_byte(output: &mut String, byte: u8) {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    output.push(char::from(HEX[usize::from(byte >> 4)]));
    output.push(char::from(HEX[usize::from(byte & 0x0f)]));
}

/// The tool's own description, lifted out of its schema for the provider's description field.
/// Providers require a string here, and an MCP tool may have no description.
pub(super) fn tool_description(tool: &ToolSchema) -> &str {
    tool.schema
        .get("description")
        .and_then(Value::as_str)
        .unwrap_or_default()
}

/// The input schema without the description that moved to the provider's description field.
pub(super) fn tool_parameters(tool: &ToolSchema) -> Value {
    let mut schema = tool.schema.clone();
    if let Some(object) = schema.as_object_mut() {
        object.remove("description");
    }
    schema
}

/// Images a successful tool returned, such as a screenshot, for the model to see.
pub(super) fn tool_result_images(
    outcome: &ToolOutcome,
) -> impl Iterator<Item = &hull_core::ArtifactRef> {
    let content = match outcome {
        ToolOutcome::Success { content } => content.as_slice(),
        _ => &[],
    };
    content.iter().filter_map(|block| match block {
        ContentBlock::Image { artifact } => Some(artifact),
        _ => None,
    })
}

pub(super) fn tool_result_text(outcome: &ToolOutcome) -> String {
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
        ToolOutcome::Denied { reason } => reason.clone(),
        ToolOutcome::Cancelled => {
            "Tool call cancelled; it may have partly run. Inspect state before retrying.".to_owned()
        }
    }
}

/// How often an unfinished upload is checked, and the least it must move in that time. A healthy
/// upload moves far more; a stuck one stops, or crawls at a few kilobytes a second.
const UPLOAD_WINDOW: Duration = Duration::from_secs(5);
const UPLOAD_WINDOW_BYTES: usize = 256 * 1024;
pub(super) const UPLOAD_CHUNK_BYTES: usize = 16 * 1024;

/// Sends a request with a large body, and sends it once more on a new connection if the upload
/// stops moving. The server cannot have replied to a body it has not fully received, so this
/// never repeats a reply. The second send is left to finish however slow the line is.
///
/// Progress is what the connection has taken from the body, which runs a few hundred kilobytes
/// ahead of the wire, so a body smaller than that is never resent.
///
/// The body is given apart from the request, so both sends share the one copy of it.
pub(crate) async fn send_upload(
    request: RequestBuilder,
    body: Vec<u8>,
    fresh_client: impl FnOnce() -> Result<reqwest::Client, ProviderError>,
    cancellation: &CancellationToken,
) -> Result<Response, ProviderError> {
    let resend = request.try_clone().ok_or(ProviderError::InvalidRequest)?;
    let (client, mut request) = request.build_split();
    let request = request
        .as_mut()
        .map_err(|_| ProviderError::InvalidRequest)?;
    let body = Bytes::from(body);
    let total = body.len();
    let taken = Arc::new(AtomicUsize::new(0));
    let started_at = Instant::now();
    let mut first = request.try_clone().ok_or(ProviderError::InvalidRequest)?;
    first
        .headers_mut()
        .insert(reqwest::header::CONTENT_LENGTH, total.into());
    *first.body_mut() = Some(counted_body(body.clone(), Arc::clone(&taken), started_at));
    let first = RequestBuilder::from_parts(client, first);
    let stuck = upload_stuck(total, || taken.load(Ordering::Relaxed));
    {
        let first = send_cancellable(first, cancellation);
        pin_mut!(first, stuck);
        match select(first, stuck).await {
            Either::Left((response, _)) => return response,
            Either::Right((taken, _)) => tracing::warn!(
                name: "hull.timing.provider_upload_resent",
                upload_bytes = total,
                taken_bytes = taken,
                elapsed_ms = started_at.elapsed().as_millis(),
                "provider upload stopped moving; sending again on a new connection"
            ),
        }
    }
    // The stuck connection stays pooled in the old client, so only a new client avoids it.
    let mut request = resend.build().map_err(map_transport_error)?;
    request
        .headers_mut()
        .insert(reqwest::header::CONTENT_LENGTH, total.into());
    *request.body_mut() = Some(counted_body(body, Arc::default(), started_at));
    let client = fresh_client()?;
    send_cancellable(
        reqwest::RequestBuilder::from_parts(client, request),
        cancellation,
    )
    .await
}

/// `body` in chunks, counting what the connection has taken and logging when it has all of it.
fn counted_body(body: Bytes, taken: Arc<AtomicUsize>, started_at: Instant) -> reqwest::Body {
    // The connection reads the body on its own task, outside the run's span.
    let span = tracing::Span::current();
    let total = body.len();
    let chunks = (0..total).step_by(UPLOAD_CHUNK_BYTES).map(move |start| {
        let end = total.min(start + UPLOAD_CHUNK_BYTES);
        taken.store(end, Ordering::Relaxed);
        if end == total {
            tracing::info!(name: "hull.timing.provider_upload_finished",
                parent: &span,
                upload_bytes = total,
                elapsed_ms = started_at.elapsed().as_millis(),
                "provider request body handed to the connection"
            );
        }
        Ok::<_, std::convert::Infallible>(body.slice(start..end))
    });
    reqwest::Body::wrap_stream(futures_util::stream::iter(chunks))
}

/// Returns once an upload of `total` bytes stops moving, with how many had gone. Waits for ever
/// once all of it has.
pub(crate) async fn upload_stuck(total: usize, taken: impl Fn() -> usize) -> usize {
    let mut before = 0;
    loop {
        tokio::time::sleep(UPLOAD_WINDOW).await;
        let now = taken();
        if now >= total {
            return std::future::pending().await;
        }
        if now - before < UPLOAD_WINDOW_BYTES {
            return now;
        }
        before = now;
    }
}

/// Sends a provider request while making cancellation interrupt connection setup and response wait.
pub(crate) async fn send_cancellable(
    request: RequestBuilder,
    cancellation: &CancellationToken,
) -> Result<Response, ProviderError> {
    if cancellation.is_cancelled() {
        return Err(ProviderError::Cancelled);
    }

    let started_at = Instant::now();
    let call_id = Uuid::now_v7().to_string();
    tracing::info!(provider_call_id = call_id, "provider request started");
    let send = request.send();
    pin_mut!(send);
    let cancellation_wait = cancellation.clone();
    let cancelled = cancellation_wait.cancelled();
    pin_mut!(cancelled);
    match select(cancelled, send).await {
        Either::Left(_) => Err(ProviderError::Cancelled),
        Either::Right((response, _)) => {
            let mut response = response.map_err(map_transport_error)?;
            let log = ProviderCallLog::response_headers(started_at, call_id, &response);
            response.extensions_mut().insert(log);
            Ok(response)
        }
    }
}

pub(crate) fn log_response_headers(response: &mut Response, secret: Option<&str>) {
    if let Some(log) = response.extensions_mut().get_mut::<ProviderCallLog>() {
        log.log_response_headers(secret);
    }
}

/// Checks HTTP status and retry semantics. The provider's own error text is shown unless it
/// echoes the request's secret.
/// One bounded GET of a subscription's limits.
pub(crate) async fn usage_json(
    request: RequestBuilder,
    token: &super::Secret,
    cancellation: &CancellationToken,
) -> Result<Value, ProviderError> {
    let request = request.timeout(std::time::Duration::from_secs(15));
    let response = send_cancellable(request, cancellation).await?;
    let response = checked_response(response, cancellation, Some(token.expose())).await?;
    let mut budget = 64 * 1024;
    response_json_with_budget(response, cancellation, &mut budget, || {
        ProviderError::Protocol
    })
    .await
}

pub(crate) async fn checked_response(
    mut response: Response,
    cancellation: &CancellationToken,
    secret: Option<&str>,
) -> Result<Response, ProviderError> {
    log_response_headers(&mut response, secret);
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
        .and_then(|value| crate::parse_retry_after(value, SystemTime::now()))
        .or_else(|| subscription_limit_reset(response.headers(), SystemTime::now()));
    let body = consume_error_body_prefix(&mut response, cancellation).await?;
    let error = serde_json::from_slice::<Value>(&body).ok();
    let mut message = error
        .as_ref()
        .and_then(|event| provider_message(event, secret));
    let source = match status {
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => ProviderError::Authentication,
        StatusCode::TOO_MANY_REQUESTS => {
            let wait = retry_after.map_or_else(
                || "Wait a moment, then try again.".to_owned(),
                |wait| format!("Try again in {}.", wait_text(wait)),
            );
            message = Some(match message {
                Some(text) => format!("{text} {wait}"),
                None => format!("Rate limited. {wait}"),
            });
            ProviderError::RateLimited { retry_after }
        }
        StatusCode::BAD_REQUEST | StatusCode::UNPROCESSABLE_ENTITY
            if error.as_ref().is_some_and(is_context_limit) =>
        {
            ProviderError::ContextWindowExceeded
        }
        StatusCode::BAD_REQUEST | StatusCode::NOT_FOUND | StatusCode::UNPROCESSABLE_ENTITY => {
            ProviderError::InvalidRequest
        }
        StatusCode::SERVICE_UNAVAILABLE => retry_after
            .map_or(ProviderError::Transient, |retry_after| {
                ProviderError::ServiceUnavailable { retry_after }
            }),
        StatusCode::REQUEST_TIMEOUT | StatusCode::GATEWAY_TIMEOUT => {
            message = Some(match message {
                Some(text) => format!("Request timed out. {text}"),
                None => "Request timed out. Try again in a moment.".to_owned(),
            });
            ProviderError::TimedOut { source: None }
        }
        StatusCode::CONFLICT => ProviderError::Transient,
        status if status.is_server_error() => ProviderError::Transient,
        _ => ProviderError::Protocol,
    };
    if status == StatusCode::PAYMENT_REQUIRED && message.is_none() {
        message = Some("Payment or credits may be required.".to_owned());
    }
    Err(ProviderError::HttpResponse {
        status: status.as_u16(),
        message,
        source: Box::new(source),
    })
}

/// When an exhausted Claude subscription window (5-hour or 7-day) resets.
fn subscription_limit_reset(
    headers: &reqwest::header::HeaderMap,
    now: SystemTime,
) -> Option<std::time::Duration> {
    ["5h", "7d"]
        .into_iter()
        .filter(|window| {
            headers
                .get(format!("anthropic-ratelimit-unified-{window}-utilization"))
                .and_then(|value| value.to_str().ok()?.parse::<f64>().ok())
                .is_some_and(|used| used >= 1.0)
        })
        .filter_map(|window| {
            let reset = headers
                .get(format!("anthropic-ratelimit-unified-{window}-reset"))?
                .to_str()
                .ok()?
                .parse::<u64>()
                .ok()?;
            (SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(reset))
                .duration_since(now)
                .ok()
        })
        .max()
}

fn wait_text(wait: std::time::Duration) -> String {
    let minutes = wait.as_secs().div_ceil(60);
    match minutes {
        0 | 1 if wait.as_secs() < 60 => format!("{} seconds", wait.as_secs().max(1)),
        1 => "1 minute".to_owned(),
        2..=119 => format!("{minutes} minutes"),
        _ => format!("{} hours", minutes.div_ceil(60)),
    }
}

pub(super) fn unsafe_character(character: char) -> bool {
    character.is_control()
        || matches!(character, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

pub(super) fn is_context_limit(event: &Value) -> bool {
    event.pointer("/error/code").and_then(Value::as_str) == Some("context_length_exceeded")
        || (event.get("type").and_then(Value::as_str) == Some("error")
            && event.pointer("/error/type").and_then(Value::as_str)
                == Some("invalid_request_error")
            && event
                .pointer("/error/message")
                .and_then(Value::as_str)
                .is_some_and(|message| {
                    message == "prompt is too long" || message.starts_with("prompt is too long:")
                }))
}

/// Scrub the provider's message before applying the display limit.
fn provider_message(value: &Value, secret: Option<&str>) -> Option<String> {
    scrub_message(value.pointer("/error/message")?.as_str()?, secret)
}

/// Whether a streamed event shows the model has started answering.
pub(super) fn is_answer_activity(event: &Result<ProviderEvent, ProviderError>) -> bool {
    event.as_ref().is_ok_and(ProviderEvent::starts_answer)
}

/// The error for a stream that closed before its finish event.
pub(super) fn unfinished_stream_error(tool_call_open: bool, after_activity: bool) -> ProviderError {
    if tool_call_open {
        ProviderError::StreamEndedDuringToolCall
    } else {
        ProviderError::StreamEnded { after_activity }
    }
}

/// Attaches the provider's scrubbed message from a stream error event to its category.
pub(super) fn stream_error(
    category: ProviderError,
    message: Option<&str>,
    secret: Option<&str>,
) -> ProviderError {
    match message.and_then(|message| scrub_message(message, secret)) {
        Some(message) => ProviderError::Reported {
            message,
            source: Box::new(category),
        },
        None => category,
    }
}

fn scrub_message(message: &str, secret: Option<&str>) -> Option<String> {
    let message: String = message
        .chars()
        .filter_map(|character| {
            if character.is_whitespace() {
                Some(' ')
            } else if unsafe_character(character) {
                None
            } else {
                Some(character)
            }
        })
        .collect();
    let mut after_bearer = false;
    let mut after_credential_label = false;
    let mut source = message.split_whitespace().peekable();
    let mut words = Vec::new();
    while let Some(word) = source.next() {
        if credential_label(word)
            && source.peek().is_some_and(|separator| {
                separator
                    .chars()
                    .all(|character| matches!(character, ':' | '='))
            })
        {
            source.next();
            after_credential_label = true;
            continue;
        }
        if after_credential_label {
            after_credential_label = false;
            after_bearer =
                word.eq_ignore_ascii_case("bearer") || word.eq_ignore_ascii_case("basic");
            words.push("[redacted]".to_owned());
            continue;
        }
        if let Some((_label, value)) = credential_assignment(word) {
            if value.is_empty() {
                after_credential_label = true;
                words.push(word.to_owned());
                continue;
            }
            after_bearer =
                value.eq_ignore_ascii_case("bearer") || value.eq_ignore_ascii_case("basic");
            words.push("[redacted]".to_owned());
            continue;
        }
        let secret = after_bearer
            || word.trim_start_matches(['(', '"', '\'']).starts_with("sk-")
            || word.to_ascii_lowercase().contains("key=");
        after_bearer = word.eq_ignore_ascii_case("bearer");
        words.push(if secret {
            "[redacted]".to_owned()
        } else if word.contains("://") {
            scrub_provider_url(word)
        } else {
            word.to_owned()
        });
    }
    let text = words.join(" ");
    if text.is_empty()
        || secret.is_some_and(|secret| {
            text.contains(secret)
                || text.contains(&base64::engine::general_purpose::STANDARD.encode(secret))
        })
    {
        return None;
    }
    Some(text.chars().take(300).collect())
}

fn credential_assignment(word: &str) -> Option<(&str, &str)> {
    let separator = word.find([':', '='])?;
    let label = word[..separator].trim_matches(|character: char| {
        !character.is_ascii_alphanumeric() && character != '_' && character != '-'
    });
    credential_label(label).then_some((
        &word[..=separator],
        word[separator + 1..].trim_matches(['"', '\'']),
    ))
}

fn credential_label(label: &str) -> bool {
    let label = label.trim_matches(|character: char| {
        !character.is_ascii_alphanumeric() && character != '_' && character != '-'
    });
    let normalized = label.to_ascii_lowercase();
    [
        "key",
        "api-key",
        "api_key",
        "x-api-key",
        "x_api_key",
        "apikey",
        "password",
        "passwd",
        "secret",
        "token",
        "authorization",
        "cookie",
        "credential",
    ]
    .iter()
    .any(|marker| normalized == *marker)
        || ["_key", "-key", "_token", "-token", "_secret", "-secret"]
            .iter()
            .any(|suffix| normalized.ends_with(suffix))
}

fn scrub_provider_url(word: &str) -> String {
    let without_query = word.split(['?', '#']).next().unwrap_or_default();
    let Some(scheme_end) = without_query.find("://") else {
        return without_query.to_owned();
    };
    let authority_start = scheme_end + 3;
    let authority_end = without_query[authority_start..]
        .find('/')
        .map_or(without_query.len(), |offset| authority_start + offset);
    let authority = &without_query[authority_start..authority_end];
    let Some(user_info_end) = authority.rfind('@') else {
        return without_query.to_owned();
    };
    format!(
        "{}[redacted]@{}{}",
        &without_query[..authority_start],
        &authority[user_info_end + 1..],
        &without_query[authority_end..]
    )
}

/// Reads a successful JSON response without accepting an unbounded provider body.
pub(crate) async fn response_json_bounded(
    response: Response,
    cancellation: &CancellationToken,
) -> Result<Value, ProviderError> {
    let mut budget = MAX_PROVIDER_RESPONSE_BYTES;
    response_json_with_budget(response, cancellation, &mut budget, || {
        ProviderError::Protocol
    })
    .await
}

pub(crate) async fn response_json_with_budget(
    response: Response,
    cancellation: &CancellationToken,
    budget: &mut usize,
    limit_error: impl Fn() -> ProviderError,
) -> Result<Value, ProviderError> {
    let mut response = response;
    if response
        .content_length()
        .is_some_and(|length| length > *budget as u64)
    {
        return Err(limit_error());
    }
    let mut bytes = Vec::new();
    loop {
        let chunk = tokio::select! {
            () = cancellation.cancelled() => return Err(ProviderError::Cancelled),
            result = response.chunk() => result.map_err(map_transport_error)?,
        };
        let Some(chunk) = chunk else {
            break;
        };
        if bytes.len().saturating_add(chunk.len()) > *budget {
            return Err(limit_error());
        }
        bytes.extend_from_slice(&chunk);
    }
    *budget -= bytes.len();
    serde_json::from_slice(&bytes).map_err(|_| ProviderError::Protocol)
}

pub(crate) fn map_transport_error(error: reqwest::Error) -> ProviderError {
    if error.is_timeout() {
        return ProviderError::timed_out_with_source(error);
    }
    if error.is_connect() {
        return ProviderError::with_source(FailureKind::Transient, error);
    }
    // A request error is a connection that dropped before the reply started. A connection cut
    // part-way through a reply arrives as a body or decode error.
    if error.is_request() || error.is_body() || error.is_decode() {
        return ProviderError::connection_dropped(error);
    }
    ProviderError::with_source(FailureKind::Other, error)
}

async fn consume_error_body_prefix(
    response: &mut Response,
    cancellation: &CancellationToken,
) -> Result<Vec<u8>, ProviderError> {
    let mut consumed = 0;
    let mut body = Vec::with_capacity(MAX_ERROR_BODY_BYTES);
    while consumed < MAX_ERROR_BODY_BYTES {
        let chunk = {
            let next = response.chunk();
            pin_mut!(next);
            let cancellation_wait = cancellation.clone();
            let cancelled = cancellation_wait.cancelled();
            pin_mut!(cancelled);
            match select(cancelled, next).await {
                Either::Left(_) => return Err(ProviderError::Cancelled),
                Either::Right((chunk, _)) => chunk,
            }
        };
        match chunk {
            Ok(Some(chunk)) => {
                let count = chunk.len().min(MAX_ERROR_BODY_BYTES - consumed);
                body.extend_from_slice(&chunk[..count]);
                consumed += count;
            }
            Ok(None) | Err(_) => break,
        }
    }
    Ok(body)
}

/// Cancellation-aware SSE framing shared by providers while each adapter owns its event schema.
pub(crate) struct SseResponseStream {
    body: BoxStream<'static, Result<Vec<u8>, reqwest::Error>>,
    cancellation: CancellationToken,
    decoder: SseDecoder,
    pending: VecDeque<String>,
    call_log: Option<ProviderCallLog>,
    done: bool,
}

impl SseResponseStream {
    pub(crate) fn new(mut response: Response, cancellation: CancellationToken) -> Self {
        let call_log = response.extensions_mut().remove::<ProviderCallLog>();
        Self {
            body: response
                .bytes_stream()
                .map(|result| result.map(|bytes| bytes.to_vec()))
                .boxed(),
            cancellation,
            decoder: SseDecoder::default(),
            pending: VecDeque::new(),
            call_log,
            done: false,
        }
    }

    /// Returns one complete SSE data event, or `None` after a clean stream end.
    pub(crate) async fn next_data(&mut self) -> Result<Option<String>, ProviderError> {
        if self.cancellation.is_cancelled() {
            self.done = true;
            self.pending.clear();
            return Err(ProviderError::Cancelled);
        }
        if let Some(data) = self.pending.pop_front() {
            if let Some(call_log) = &mut self.call_log {
                call_log.first_event();
            }
            return Ok(Some(data));
        }
        if self.done {
            return Ok(None);
        }

        loop {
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
                return Err(ProviderError::Cancelled);
            };
            match chunk {
                Some(Ok(chunk)) => {
                    if let Ok(events) = self.decoder.push(&chunk) {
                        self.pending.extend(events);
                    } else {
                        self.done = true;
                        self.pending.clear();
                        return Err(ProviderError::Protocol);
                    }
                }
                Some(Err(error)) => {
                    self.done = true;
                    self.pending.clear();
                    return Err(map_transport_error(error));
                }
                None => {
                    self.done = true;
                    if self.decoder.finish().is_err() {
                        self.pending.clear();
                        return Err(ProviderError::Protocol);
                    }
                    return Ok(None);
                }
            }
            if let Some(data) = self.pending.pop_front() {
                if let Some(call_log) = &mut self.call_log {
                    call_log.first_event();
                }
                return Ok(Some(data));
            }
        }
    }
}

/// A continuation whose original tool catalog had a wire-name collision.
#[cfg(test)]
pub(super) fn wire_name_replay_fixture() -> (
    String,
    hull_core::ToolCall,
    hull_core::ToolResult,
    ToolSchema,
) {
    use hull_core::{ProviderCallId, ToolCallId};

    let schema = crate::adapters::tests::http::tool;
    let first_catalog = [schema("a.b"), schema("a__b")];
    let original_wire_name = WireToolNames::new(&first_catalog)
        .expect("fixture names are distinct")
        .wire("a.b");
    let call_id = ToolCallId::new();
    let call = hull_core::ToolCall::new(call_id, "a.b", serde_json::json!({}))
        .expect("fixture call is valid")
        .with_provider_call_id(ProviderCallId::new("call-1").expect("fixture provider ID is valid"))
        .with_provider_wire_name(original_wire_name.clone());
    let result = hull_core::ToolResult::new(
        call_id,
        ToolOutcome::Success {
            content: vec![ContentBlock::Text {
                text: "done".into(),
            }],
        },
    );
    (original_wire_name, call, result, schema("a.b"))
}

#[cfg(test)]
mod tests {
    use std::error::Error as _;

    use super::{
        map_transport_error, provider_message, safe_provider_request_id, subscription_limit_reset,
        trusted_provider_endpoint, wait_text,
    };

    #[test]
    fn request_ids_are_limited_to_trusted_provider_endpoints() {
        assert!(trusted_provider_endpoint(
            &reqwest::Url::parse("https://api.anthropic.com/v1/messages").unwrap()
        ));
        assert!(trusted_provider_endpoint(
            &reqwest::Url::parse("https://api.openai.com/v1/responses").unwrap()
        ));
        assert!(trusted_provider_endpoint(
            &reqwest::Url::parse("https://chatgpt.com/backend-api/codex/responses").unwrap()
        ));
        assert!(!trusted_provider_endpoint(
            &reqwest::Url::parse("https://api.openai.com.example/v1/responses").unwrap()
        ));
        assert!(!trusted_provider_endpoint(
            &reqwest::Url::parse("http://api.anthropic.com/v1/messages").unwrap()
        ));
        assert!(!safe_provider_request_id(
            "credential-value",
            Some("credential-value")
        ));
    }

    #[test]
    fn tool_name_collisions_stay_distinct_and_dispatch_to_the_called_tool() {
        let tools = ["a.b", "a__b"].map(crate::adapters::tests::http::tool);
        let names = super::WireToolNames::new(&tools).expect("distinct names");
        let dotted = names.wire("a.b");
        assert!(dotted != "a__b" && dotted.starts_with("a_b_") && dotted.len() <= 64);
        assert_eq!(names.wire("a__b"), "a__b");
        assert_eq!(names.get(&dotted).map(String::as_str), Some("a.b"));
        assert_eq!(names.get("a__b").map(String::as_str), Some("a__b"));
    }

    #[test]
    fn a_used_up_subscription_window_says_when_it_resets() {
        use std::time::{Duration, SystemTime};
        let now = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000);
        let mut headers = reqwest::header::HeaderMap::new();
        for (name, value) in [
            ("anthropic-ratelimit-unified-5h-utilization", "1.0"),
            ("anthropic-ratelimit-unified-5h-reset", "1003600"),
            ("anthropic-ratelimit-unified-7d-utilization", "0.4"),
            ("anthropic-ratelimit-unified-7d-reset", "1500000"),
        ] {
            headers.insert(name, value.parse().unwrap());
        }
        let wait = subscription_limit_reset(&headers, now).unwrap();
        assert_eq!(wait, Duration::from_secs(3600));
        assert_eq!(wait_text(wait), "60 minutes");
        assert_eq!(wait_text(Duration::from_secs(12)), "12 seconds");
        assert_eq!(wait_text(Duration::from_secs(5 * 3600)), "5 hours");
        headers.insert(
            "anthropic-ratelimit-unified-5h-utilization",
            "0.9".parse().unwrap(),
        );
        assert_eq!(subscription_limit_reset(&headers, now), None);
    }

    #[test]
    fn transport_classification_keeps_a_redacted_reqwest_source() {
        let source = reqwest::Client::new()
            .get("not a URL")
            .build()
            .expect_err("the URL is invalid");
        let error = map_transport_error(source);

        assert_eq!(error.failure_kind(), crate::FailureKind::Other);
        let redacted_source = error.source().expect("the provider cause is retained");
        assert!(
            redacted_source
                .source()
                .is_some_and(<dyn std::error::Error>::is::<reqwest::Error>)
        );
        assert_eq!(
            format!("{redacted_source:?}"),
            "ProviderErrorSource([REDACTED])"
        );
        assert_eq!(
            error.to_string(),
            "The provider returned an unexpected response. Check the transcript, then send a message here to continue."
        );
    }

    #[tokio::test]
    async fn a_provider_timeout_explains_the_failure() {
        use std::{io::Read, time::Duration};

        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/", listener.local_addr().unwrap());
        let (release, wait) = std::sync::mpsc::channel::<()>();
        let server = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            assert_ne!(socket.read(&mut [0; 4096]).unwrap(), 0);
            wait.recv().unwrap();
        });
        let source = reqwest::Client::builder()
            .timeout(Duration::from_millis(250))
            .build()
            .unwrap()
            .get(url)
            .send()
            .await
            .expect_err("provider did not respond");
        release.send(()).unwrap();
        server.join().unwrap();

        let error = map_transport_error(source);
        assert_eq!(error.failure_kind(), crate::FailureKind::Transient);
        assert_eq!(
            error.to_string(),
            "The provider request timed out. Check the transcript, then send a message here to continue."
        );
    }

    #[tokio::test]
    async fn a_reply_cut_part_way_through_is_a_transient_failure() {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            let read = socket.read(&mut [0; 4096]).unwrap();
            assert_ne!(read, 0);
            socket
                .write_all(b"HTTP/1.1 200 OK\r\ntransfer-encoding: chunked\r\n\r\n5\r\ndata:\r\n")
                .unwrap();
        });
        let mut response = reqwest::Client::new().get(url).send().await.unwrap();
        let cut = loop {
            match response.chunk().await {
                Ok(chunk) => assert!(chunk.is_some(), "the cut reply ended cleanly"),
                Err(error) => break error,
            }
        };
        server.join().unwrap();
        assert_eq!(
            map_transport_error(cut).failure_kind(),
            crate::FailureKind::Transient
        );
    }

    #[test]
    fn provider_message_scrubs_credential_headers_and_assignments() {
        let body = serde_json::json!({"error": {"message":
            "Request failed with x-api-key: secret-value and password=another-secret Authorization: Bearer auth-secret API key: exposed-secret api_key = spaced-secret password = spaced-password-secret x-api-key : spaced-header-secret More at https://user:password@provider.example/path"
        }});

        let message = provider_message(&body, None).expect("message");

        assert!(!message.contains("secret-value"));
        assert!(!message.contains("another-secret"));
        assert!(!message.contains("auth-secret"));
        assert!(!message.contains("exposed-secret"));
        assert!(!message.contains("spaced-secret"));
        assert!(!message.contains("spaced-password-secret"));
        assert!(!message.contains("spaced-header-secret"));
        assert!(!message.contains("user:password"));
        assert!(message.contains("provider.example/path"));
        assert!(message.contains("x-api-key: [redacted]"));
        assert!(message.contains("[redacted]"));
    }

    #[test]
    fn provider_message_strips_controls_before_detecting_credentials() {
        let body = serde_json::json!({"error": {"message": "Credit\u{0} low\napi_\u{202e}key=synthetic-secret\u{7} See https://example.test/path?token=private#fragment"}});
        let message = provider_message(&body, None).unwrap();
        assert!(message.contains("Credit low"));
        assert!(!message.contains("synthetic-secret"));
        assert!(!message.contains("private"));
        assert!(!message.chars().any(super::unsafe_character));
    }

    #[test]
    fn provider_message_scrubs_keys_and_query_strings() {
        let body = serde_json::json!({"error": {"message":
            "Credit balance too low (key=abc). Bearer eyJtoken sk-ant-secret see https://console.example.com/plans?token=private#top for plans"
        }});

        let message = provider_message(&body, None).expect("message");

        assert_eq!(
            message,
            "Credit balance too low [redacted] Bearer [redacted] [redacted] see https://console.example.com/plans for plans"
        );
        let long = serde_json::json!({"error": {"message": "x".repeat(900)}});
        assert_eq!(provider_message(&long, None).map(|m| m.len()), Some(300));
        let boundary =
            serde_json::json!({"error": {"message": format!("{} sample", "x".repeat(297))}});
        assert_eq!(provider_message(&boundary, Some("sample")), None);
    }
}
