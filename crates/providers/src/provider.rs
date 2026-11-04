use futures_util::Stream;
use hull_core::{Message, TokenUsage, ToolSchema};
use std::{error::Error as StdError, fmt, future::Future, pin::Pin, sync::Arc, time::Duration};
use tokio_util::sync::CancellationToken;

use crate::{CapabilityAvailability, FailureKind, Route};

/// Provider-neutral generation effort levels understood by the configured adapters.
#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ProviderEffort {
    Low,
    Medium,
    High,
}

impl ProviderEffort {
    /// Returns the lowercase provider wire value.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
        }
    }
}

impl std::str::FromStr for ProviderEffort {
    type Err = ();

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "low" => Ok(Self::Low),
            "medium" => Ok(Self::Medium),
            "high" => Ok(Self::High),
            _ => Err(()),
        }
    }
}

/// Boxed future used to keep [`Provider`] object-safe without an async-trait dependency.
pub type ProviderFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// A provider response stream. Events are emitted only after their wire event is complete.
pub type ProviderStream = Pin<Box<dyn Stream<Item = Result<ProviderEvent, ProviderError>> + Send>>;

const MAX_PROVIDER_HTTP_ERROR_MESSAGE_CHARS: usize = 240;
const SAFE_ANTHROPIC_ERROR_FIELDS: &[&str] = &[
    "allowed_callers",
    "cache_control",
    "citations",
    "content",
    "data",
    "description",
    "enum",
    "format",
    "id",
    "input",
    "input_schema",
    "items",
    "max_results",
    "max_tokens",
    "max_uses",
    "media_type",
    "messages",
    "metadata",
    "model",
    "name",
    "output_config",
    "properties",
    "query",
    "reason",
    "required",
    "role",
    "schema",
    "source",
    "stop_sequences",
    "stream",
    "system",
    "temperature",
    "text",
    "thinking",
    "tool_choice",
    "tools",
    "top_p",
    "type",
    "url",
    "value",
];

/// Conservative, bounded text from a provider HTTP error response.
///
/// Only sanitized messages can be constructed by provider adapters. Messages that look like they
/// contain credentials, URLs, or quoted request data are omitted rather than exposed.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct SafeProviderHttpErrorMessage(Option<String>);

impl SafeProviderHttpErrorMessage {
    pub(crate) fn from_untrusted(message: Option<&str>) -> Self {
        let Some(message) = message.map(str::trim).filter(|message| !message.is_empty()) else {
            return Self(None);
        };
        let Some((path, detail)) = message.split_once(':') else {
            return Self(None);
        };
        let Some(path) = safe_provider_error_path(path.trim()) else {
            return Self(None);
        };
        let summary = safe_provider_error_summary(detail);
        let bounded: String = format!("{path}: {summary}")
            .chars()
            .take(MAX_PROVIDER_HTTP_ERROR_MESSAGE_CHARS)
            .collect();
        Self(Some(bounded))
    }
}

fn safe_provider_error_path(path: &str) -> Option<String> {
    if path.is_empty()
        || path.len() > 120
        || !path.is_ascii()
        || !path
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.' | b'[' | b']'))
    {
        return None;
    }

    let normalized = path.replace(['[', ']'], ".");
    for segment in normalized.split('.').filter(|segment| !segment.is_empty()) {
        if segment.bytes().all(|byte| byte.is_ascii_digit()) {
            continue;
        }
        if !SAFE_ANTHROPIC_ERROR_FIELDS.contains(&segment) {
            return None;
        }
    }
    Some(path.to_owned())
}

fn safe_provider_error_summary(detail: &str) -> &'static str {
    let detail = detail.to_ascii_lowercase();
    if detail.contains("extra inputs are not permitted") {
        "extra inputs are not permitted"
    } else if detail.contains("field required") {
        "field required"
    } else if detail.contains("not supported") {
        "not supported"
    } else if detail.contains("not permitted") {
        "not permitted"
    } else if detail.contains("unknown field") || detail.contains("unknown parameter") {
        "unknown field or parameter"
    } else if detail.contains("missing") {
        "missing value"
    } else if detail.contains("expected") || detail.contains("should be") {
        "invalid value"
    } else if detail.contains("too many") || detail.contains("maximum") {
        "maximum limit exceeded"
    } else if detail.contains("too few") || detail.contains("minimum") {
        "minimum limit not met"
    } else if detail.contains("invalid") {
        "invalid value"
    } else {
        "provider validation failed"
    }
}

impl fmt::Display for SafeProviderHttpErrorMessage {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(message) = &self.0 {
            write!(formatter, ": {message}")?;
        }
        Ok(())
    }
}

/// Documented request or token rate window observed on an OAuth model response.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum RateLimitWindowKind {
    Requests,
    Tokens,
    ProjectTokens,
    InputTokens,
    OutputTokens,
}

impl RateLimitWindowKind {
    /// User-facing label that explicitly identifies this as a request rate limit, not a plan cap.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Requests => "request rate limit",
            Self::Tokens => "token rate limit",
            Self::ProjectTokens => "project token rate limit",
            Self::InputTokens => "input token rate limit",
            Self::OutputTokens => "output token rate limit",
        }
    }
}

/// A provider-reported rate window. Missing or invalid headers are represented as unknown values.
#[derive(Clone, Debug, PartialEq)]
pub struct ProviderRateLimitWindow {
    pub kind: RateLimitWindowKind,
    pub used_fraction: Option<f32>,
    pub resets_at_unix_seconds: Option<u64>,
}

/// A source returned by a provider's native web-search service.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProviderSearchResult {
    pub title: String,
    pub url: String,
    pub snippet: String,
}

/// Immutable, attempt-scoped input for one generation request.
///
/// This type deliberately does not implement `Debug`: message content and tool schemas may be
/// sensitive. The route's custom Debug implementation redacts its endpoint and credential.
pub struct ProviderRequest {
    route: Route,
    messages: Vec<Message>,
    tools: Vec<ToolSchema>,
    max_output_tokens: Option<u32>,
    effort: Option<ProviderEffort>,
}

impl ProviderRequest {
    #[must_use]
    pub const fn new(
        route: Route,
        messages: Vec<Message>,
        tools: Vec<ToolSchema>,
        max_output_tokens: Option<u32>,
    ) -> Self {
        Self {
            route,
            messages,
            tools,
            max_output_tokens,
            effort: None,
        }
    }

    /// Sets an optional provider-supported reasoning effort.
    #[must_use]
    pub const fn with_effort(mut self, effort: Option<ProviderEffort>) -> Self {
        self.effort = effort;
        self
    }

    #[must_use]
    pub const fn route(&self) -> &Route {
        &self.route
    }

    #[must_use]
    pub fn messages(&self) -> &[Message] {
        &self.messages
    }

    #[must_use]
    pub fn tools(&self) -> &[ToolSchema] {
        &self.tools
    }

    #[must_use]
    pub const fn max_output_tokens(&self) -> Option<u32> {
        self.max_output_tokens
    }

    #[must_use]
    pub const fn effort(&self) -> Option<ProviderEffort> {
        self.effort
    }
}

/// Normalized provider output. Tool arguments remain fragments until the stream emits
/// `ToolCallComplete`; consumers must never dispatch a partial proposal.
#[derive(Clone, PartialEq)]
#[non_exhaustive]
pub enum ProviderEvent {
    TextDelta(String),
    ToolCallStarted {
        index: u32,
        provider_call_id: hull_core::ProviderCallId,
        name: String,
    },
    /// Marks a started tool call whose nonempty provider name was absent from this request.
    ToolCallNotRequested {
        index: u32,
    },
    ToolCallArgumentsDelta {
        index: u32,
        fragment: String,
    },
    ToolCallComplete {
        index: u32,
        provider_call_id: hull_core::ProviderCallId,
        name: String,
        arguments: serde_json::Value,
    },
    Usage(TokenUsage),
    RateLimitWindow(ProviderRateLimitWindow),
    Completed,
    Incomplete,
}

/// Safe, provider-neutral failure classes for routing and retry decisions.
#[derive(Clone, thiserror::Error)]
#[non_exhaustive]
pub enum ProviderError {
    #[error(
        "Hull could not verify your provider sign-in. Check your credentials in Settings, then try again."
    )]
    Authentication,
    #[error(
        "No provider sign-in is saved. Run `hull auth login PROVIDER [--route ID]` or connect the provider in Settings, then try again."
    )]
    MissingOAuthProfile,
    #[error(
        "Hull could not read the saved provider sign-in. Reconnect the provider in Settings, then try again."
    )]
    CredentialStateUnavailable,
    #[error(
        "Hull cannot access your saved sign-in. Unlock Keychain or allow Hull access, then try again."
    )]
    KeychainAccessDenied,
    #[error("The provider is receiving too many requests. Wait a moment, then try again.")]
    RateLimited { retry_after: Option<Duration> },
    #[error("The provider could not complete the request. Try again in a moment.")]
    Transient,
    #[error(
        "The provider could not accept this request. Check your provider settings, then try again."
    )]
    InvalidRequest,
    #[error(
        "This request is too long for the selected model. Shorten it or choose a model that accepts longer requests."
    )]
    ContextWindowExceeded,
    #[error(
        "The selected model does not support this action. Choose a model that does, then try again."
    )]
    UnsupportedCapability,
    #[error("The provider request was canceled.")]
    Cancelled,
    #[error(
        "The response reached its {max_output_tokens}-token limit. Increase the output limit or ask for a shorter response."
    )]
    MaxTokens { max_output_tokens: u32 },
    #[error("The provider returned an unexpected response. Try again in a moment.")]
    Protocol,
    #[error("The provider returned an unexpected response. Try again in a moment.")]
    ProtocolDiagnostic {
        diagnostic: Box<ProviderProtocolDiagnostic>,
        #[source]
        source: Option<Box<ProviderErrorSource>>,
    },
    #[error(
        "The provider could not complete the request. Check your provider connection, then try again."
    )]
    HttpResponse {
        status: u16,
        error_type: &'static str,
        message: SafeProviderHttpErrorMessage,
        #[source]
        source: Box<Self>,
    },
    #[error("{class}")]
    Caused {
        class: ProviderErrorClass,
        #[source]
        source: Box<ProviderErrorSource>,
    },
}

/// Bounded, safe protocol details retained for diagnostics.
#[derive(Clone)]
pub struct ProviderProtocolDiagnostic {
    pub http_status: Option<u16>,
    pub error_type: Option<&'static str>,
    pub event_type: &'static str,
    pub block_type: Option<&'static str>,
    pub delta_type: Option<&'static str>,
    pub event_types: Box<[&'static str]>,
    pub open_tool_blocks: usize,
    pub stop_reason: Option<&'static str>,
    pub stop_seen: bool,
    pub anthropic_tool_use_start: Option<AnthropicToolUseStartDiagnostic>,
}

/// Redacted structural flags for an Anthropic tool-use start event.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct AnthropicToolUseStartDiagnostic {
    pub index: AnthropicToolIndexShape,
    pub id: AnthropicToolIdShape,
    pub name: AnthropicToolNameMatch,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AnthropicToolIndexShape {
    Valid,
    Invalid,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AnthropicToolIdShape {
    Missing,
    NotString,
    Empty,
    NonEmpty,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AnthropicToolNameMatch {
    Missing,
    NotString,
    NotRequested,
    Requested,
}

impl fmt::Display for ProviderProtocolDiagnostic {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("The provider returned an unexpected response.")
    }
}

impl fmt::Debug for ProviderProtocolDiagnostic {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ProviderProtocolDiagnostic")
            .field("http_status", &self.http_status)
            .field("error_type", &self.error_type)
            .field("event_type", &self.event_type)
            .field("block_type", &self.block_type)
            .field("delta_type", &self.delta_type)
            .field("event_types", &self.event_types)
            .field("open_tool_blocks", &self.open_tool_blocks)
            .field("stop_reason", &self.stop_reason)
            .field("stop_seen", &self.stop_seen)
            .field("anthropic_tool_use_start", &self.anthropic_tool_use_start)
            .finish()
    }
}

/// Safe classification for a provider failure that also retains its typed source.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProviderErrorClass {
    Authentication,
    CredentialStateUnavailable,
    KeychainAccessDenied,
    InvalidRequest,
    Protocol,
    Transient,
}

impl fmt::Display for ProviderErrorClass {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Authentication => {
                "Hull could not verify your provider sign-in. Check your credentials in Settings, then try again."
            }
            Self::CredentialStateUnavailable => {
                "Hull could not read the saved provider sign-in. Reconnect the provider in Settings, then try again."
            }
            Self::KeychainAccessDenied => {
                "Hull cannot access your saved sign-in. Unlock Keychain or allow Hull access, then try again."
            }
            Self::InvalidRequest => {
                "The provider could not accept this request. Check your provider settings, then try again."
            }
            Self::Protocol => "The provider returned an unexpected response. Try again in a moment.",
            Self::Transient => "The provider could not complete the request. Try again in a moment.",
        })
    }
}

/// Retains a provider error source while ensuring ordinary formatting stays redacted.
#[derive(Clone)]
pub struct ProviderErrorSource(Arc<dyn StdError + Send + Sync>);

impl ProviderErrorSource {
    fn new<E>(source: E) -> Self
    where
        E: StdError + Send + Sync + 'static,
    {
        Self(Arc::new(source))
    }
}

impl fmt::Debug for ProviderErrorSource {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("ProviderErrorSource([REDACTED])")
    }
}

impl fmt::Display for ProviderErrorSource {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("provider error source ([REDACTED])")
    }
}

impl StdError for ProviderErrorSource {
    fn source(&self) -> Option<&(dyn StdError + 'static)> {
        Some(self.0.as_ref())
    }
}

impl PartialEq for ProviderErrorSource {
    fn eq(&self, _other: &Self) -> bool {
        true
    }
}

impl Eq for ProviderErrorSource {}

impl ProviderError {
    /// Attach a typed cause while preserving the public provider failure class.
    #[must_use]
    pub fn with_source<E>(class: ProviderErrorClass, source: E) -> Self
    where
        E: StdError + Send + Sync + 'static,
    {
        Self::Caused {
            class,
            source: Box::new(ProviderErrorSource::new(source)),
        }
    }

    /// Adds an original cause to a safe protocol diagnostic without changing its public details.
    #[must_use]
    pub(crate) fn with_protocol_diagnostic_source(self, source: ProviderErrorSource) -> Self {
        match self {
            Self::ProtocolDiagnostic { diagnostic, .. } => Self::ProtocolDiagnostic {
                diagnostic,
                source: Some(Box::new(source)),
            },
            other => other,
        }
    }
}

impl ProviderErrorClass {
    const fn failure_kind(self) -> FailureKind {
        match self {
            Self::Authentication => FailureKind::Authentication,
            Self::CredentialStateUnavailable | Self::KeychainAccessDenied | Self::Protocol => {
                FailureKind::Other
            }
            Self::InvalidRequest => FailureKind::InvalidRequest,
            Self::Transient => FailureKind::Transient,
        }
    }

    fn matches(self, error: &ProviderError) -> bool {
        matches!(
            (self, error),
            (Self::Authentication, ProviderError::Authentication)
                | (
                    Self::CredentialStateUnavailable,
                    ProviderError::CredentialStateUnavailable
                )
                | (
                    Self::KeychainAccessDenied,
                    ProviderError::KeychainAccessDenied
                )
                | (Self::InvalidRequest, ProviderError::InvalidRequest)
                | (Self::Protocol, ProviderError::Protocol)
                | (Self::Transient, ProviderError::Transient)
        )
    }
}

impl PartialEq for ProviderError {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Caused { class, .. }, Self::Caused { class: other, .. }) => class == other,
            (Self::Caused { class, .. }, other) => class.matches(other),
            (this, Self::Caused { class, .. }) => class.matches(this),
            (Self::RateLimited { retry_after }, Self::RateLimited { retry_after: other }) => {
                retry_after == other
            }
            (
                Self::MaxTokens { max_output_tokens },
                Self::MaxTokens {
                    max_output_tokens: other,
                },
            ) => max_output_tokens == other,
            (
                Self::ProtocolDiagnostic { diagnostic, .. },
                Self::ProtocolDiagnostic {
                    diagnostic: other, ..
                },
            ) => {
                diagnostic.http_status == other.http_status
                    && diagnostic.error_type == other.error_type
                    && diagnostic.event_type == other.event_type
                    && diagnostic.block_type == other.block_type
                    && diagnostic.delta_type == other.delta_type
                    && diagnostic.event_types == other.event_types
                    && diagnostic.open_tool_blocks == other.open_tool_blocks
                    && diagnostic.stop_reason == other.stop_reason
                    && diagnostic.stop_seen == other.stop_seen
                    && diagnostic.anthropic_tool_use_start == other.anthropic_tool_use_start
            }
            (
                Self::HttpResponse {
                    status,
                    error_type,
                    message,
                    source,
                },
                Self::HttpResponse {
                    status: other_status,
                    error_type: other_type,
                    message: other_message,
                    source: other_source,
                },
            ) => {
                status == other_status
                    && error_type == other_type
                    && message == other_message
                    && source == other_source
            }
            (this, other) => std::mem::discriminant(this) == std::mem::discriminant(other),
        }
    }
}

impl Eq for ProviderError {}

impl fmt::Debug for ProviderError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Authentication => formatter.write_str("Authentication"),
            Self::MissingOAuthProfile => formatter.write_str("MissingOAuthProfile"),
            Self::CredentialStateUnavailable => formatter.write_str("CredentialStateUnavailable"),
            Self::KeychainAccessDenied => formatter.write_str("KeychainAccessDenied"),
            Self::RateLimited { retry_after } => formatter
                .debug_struct("RateLimited")
                .field("retry_after", retry_after)
                .finish(),
            Self::Transient => formatter.write_str("Transient"),
            Self::InvalidRequest => formatter.write_str("InvalidRequest"),
            Self::ContextWindowExceeded => formatter.write_str("ContextWindowExceeded"),
            Self::UnsupportedCapability => formatter.write_str("UnsupportedCapability"),
            Self::Cancelled => formatter.write_str("Cancelled"),
            Self::MaxTokens { max_output_tokens } => formatter
                .debug_struct("MaxTokens")
                .field("max_output_tokens", max_output_tokens)
                .finish(),
            Self::Protocol => formatter.write_str("Protocol"),
            Self::ProtocolDiagnostic {
                diagnostic, source, ..
            } => formatter
                .debug_struct("ProtocolDiagnostic")
                .field("http_status", &diagnostic.http_status)
                .field("error_type", &diagnostic.error_type)
                .field("event_type", &diagnostic.event_type)
                .field("block_type", &diagnostic.block_type)
                .field("delta_type", &diagnostic.delta_type)
                .field("event_types", &diagnostic.event_types)
                .field("open_tool_blocks", &diagnostic.open_tool_blocks)
                .field("stop_reason", &diagnostic.stop_reason)
                .field("stop_seen", &diagnostic.stop_seen)
                .field(
                    "anthropic_tool_use_start",
                    &diagnostic.anthropic_tool_use_start,
                )
                .field("source", source)
                .finish(),
            Self::HttpResponse {
                status,
                error_type,
                message,
                source,
            } => formatter
                .debug_struct("HttpResponse")
                .field("status", status)
                .field("error_type", error_type)
                .field("message", message)
                .field("source", source)
                .finish(),
            Self::Caused { class, source } => formatter
                .debug_struct("Caused")
                .field("class", class)
                .field("source", source)
                .finish(),
        }
    }
}

/// Provider adapter boundary. Implementations are immutable and may be shared across routes.
///
/// Route availability is the validated catalog snapshot used for routing. This method reports
/// what this adapter can actually serve for that route. Runtime must require both values to
/// satisfy the request and fail closed on disagreement. A provider must honor cancellation before
/// returning the stream with [`ProviderError::Cancelled`]. If cancellation occurs while streaming,
/// it must stop promptly, emit at most one `Cancelled` error, and discard any incomplete tool-call
/// fragments rather than emitting a complete proposal for them.
pub trait Provider: Send + Sync {
    fn capabilities(&self, route: &Route) -> CapabilityAvailability;

    /// Returns a stable attribution label when this route supports provider-native web search.
    fn native_web_search_provider(&self, _route: &Route) -> Option<&'static str> {
        None
    }

    /// Performs one bounded provider-native web search. Adapters that do not support the route
    /// should return [`ProviderError::UnsupportedCapability`].
    fn native_web_search(
        &self,
        _route: &Route,
        _query: &str,
        _max_results: usize,
        _cancellation: CancellationToken,
    ) -> ProviderFuture<'_, Result<Vec<ProviderSearchResult>, ProviderError>> {
        Box::pin(async { Err(ProviderError::UnsupportedCapability) })
    }

    /// Validates route-local readiness without sending a provider request or reading credentials.
    /// Runtime calls this before admitting a run so deterministic local configuration failures do
    /// not leave a run whose provider outcome appears ambiguous. Implementations should only
    /// return errors when they can prove that no request has been sent.
    ///
    /// # Errors
    ///
    /// Returns an error only when route-local readiness fails before provider dispatch and no
    /// request has been sent.
    fn preflight_route(&self, _route: &Route) -> Result<(), ProviderError> {
        Ok(())
    }

    /// Window kinds this OAuth route can report. `None` means the route is not OAuth-backed.
    fn oauth_rate_limit_window_kinds(&self, _route: &Route) -> Option<Vec<RateLimitWindowKind>> {
        None
    }

    /// Counts the exact model input for a request when the provider offers a trusted preflight.
    ///
    /// Implementations without an exact provider-side counter fail closed. Callers must not
    /// substitute a character or byte heuristic for this result.
    fn count_input_tokens(
        &self,
        _request: ProviderRequest,
        _cancellation: CancellationToken,
    ) -> ProviderFuture<'_, Result<u32, ProviderError>> {
        Box::pin(async { Err(ProviderError::UnsupportedCapability) })
    }

    fn stream(
        &self,
        request: ProviderRequest,
        cancellation: CancellationToken,
    ) -> ProviderFuture<'_, Result<ProviderStream, ProviderError>>;
}

impl ProviderError {
    /// Converts a safe provider error class into the retry-policy class.
    #[must_use]
    pub fn failure_kind(&self) -> FailureKind {
        match self {
            Self::Authentication | Self::MissingOAuthProfile => FailureKind::Authentication,
            Self::CredentialStateUnavailable | Self::KeychainAccessDenied => FailureKind::Other,
            Self::RateLimited { .. } => FailureKind::RateLimited,
            Self::Transient => FailureKind::Transient,
            Self::InvalidRequest => FailureKind::InvalidRequest,
            Self::ContextWindowExceeded => FailureKind::ContextWindowExceeded,
            Self::UnsupportedCapability => FailureKind::UnsupportedCapability,
            Self::Cancelled => FailureKind::Cancelled,
            Self::MaxTokens { .. } | Self::Protocol | Self::ProtocolDiagnostic { .. } => {
                FailureKind::Other
            }
            Self::HttpResponse { source, .. } => source.failure_kind(),
            Self::Caused { class, .. } => class.failure_kind(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{CapabilityAvailability, Provider, ProviderEvent, ProviderRequest, ProviderStream};
    use futures_util::{StreamExt, stream};
    use hull_core::ProviderCallId;

    #[test]
    fn provider_http_error_message_keeps_only_allowlisted_structure_and_reason() {
        let message = SafeProviderHttpErrorMessage::from_untrusted(Some(
            "messages.0.content.2.type: Extra inputs are not permitted; api_key=sk-ant-secret",
        ));

        assert_eq!(
            message.to_string(),
            ": messages.0.content.2.type: extra inputs are not permitted"
        );
        assert!(!format!("{message:?} {message}").contains("sk-ant-secret"));
        assert!(!format!("{message:?} {message}").contains("api_key"));
    }

    #[test]
    fn provider_http_error_message_discards_unstructured_or_secret_paths() {
        for unsafe_message in [
            "unexpected prompt text without a field path",
            "messages.0.api_key: field required",
            "private-user-field: field required",
        ] {
            assert_eq!(
                SafeProviderHttpErrorMessage::from_untrusted(Some(unsafe_message)),
                SafeProviderHttpErrorMessage::default(),
                "unsafe diagnostic was retained: {unsafe_message}"
            );
        }
    }

    #[test]
    fn provider_http_error_message_is_character_bounded() {
        let path = "messages.0.content.".repeat(30);
        let message = SafeProviderHttpErrorMessage::from_untrusted(Some(&format!(
            "{path}type: field required"
        )));

        assert!(message.to_string().chars().count() <= MAX_PROVIDER_HTTP_ERROR_MESSAGE_CHARS + 2);
    }

    struct ScriptedProvider;

    impl Provider for ScriptedProvider {
        fn capabilities(&self, _route: &Route) -> CapabilityAvailability {
            CapabilityAvailability::default()
        }

        fn stream(
            &self,
            _request: ProviderRequest,
            _cancellation: CancellationToken,
        ) -> ProviderFuture<'_, Result<ProviderStream, ProviderError>> {
            Box::pin(async {
                let events = vec![
                    Ok(ProviderEvent::TextDelta("answer".to_owned())),
                    Ok(ProviderEvent::ToolCallStarted {
                        index: 0,
                        provider_call_id: ProviderCallId::new("native-call-1").unwrap(),
                        name: "lookup".to_owned(),
                    }),
                    Ok(ProviderEvent::ToolCallArgumentsDelta {
                        index: 0,
                        fragment: "{\"id\":".to_owned(),
                    }),
                    Ok(ProviderEvent::ToolCallComplete {
                        index: 0,
                        provider_call_id: ProviderCallId::new("native-call-1").unwrap(),
                        name: "lookup".to_owned(),
                        arguments: serde_json::json!({"id": 7}),
                    }),
                    Ok(ProviderEvent::Usage(TokenUsage {
                        input: 3,
                        output: 2,
                        cache_read: Some(0),
                        cache_write: Some(0),
                        cache_write_details: None,
                    })),
                    Ok(ProviderEvent::Completed),
                ];
                Ok(Box::pin(stream::iter(events)) as ProviderStream)
            })
        }
    }

    #[tokio::test]
    async fn scripted_provider_streams_in_order_through_complete_call_and_usage() {
        let route = Route::new(
            crate::RouteId::from("scripted"),
            crate::ProviderId::from("scripted"),
            "https://example.invalid",
            "scripted-model",
            None,
            crate::RouteCapabilities::default(),
        );
        let request = ProviderRequest::new(route, Vec::new(), Vec::new(), None);
        let mut events = ScriptedProvider
            .stream(request, CancellationToken::new())
            .await
            .unwrap();

        assert!(matches!(
            events.next().await,
            Some(Ok(ProviderEvent::TextDelta(_)))
        ));
        assert!(matches!(
            events.next().await,
            Some(Ok(ProviderEvent::ToolCallStarted { .. }))
        ));
        assert!(matches!(
            events.next().await,
            Some(Ok(ProviderEvent::ToolCallArgumentsDelta { .. }))
        ));
        assert!(matches!(
            events.next().await,
            Some(Ok(ProviderEvent::ToolCallComplete { .. }))
        ));
        assert!(matches!(
            events.next().await,
            Some(Ok(ProviderEvent::Usage(_)))
        ));
        assert!(matches!(
            events.next().await,
            Some(Ok(ProviderEvent::Completed))
        ));
        assert!(events.next().await.is_none());
    }

    #[test]
    fn provider_error_remains_small_enough_for_result_hot_paths() {
        assert!(
            std::mem::size_of::<ProviderError>() < 96,
            "ProviderError size is {} bytes",
            std::mem::size_of::<ProviderError>()
        );
    }

    #[test]
    fn protocol_diagnostics_stay_out_of_user_visible_error_text() {
        let error = ProviderError::ProtocolDiagnostic {
            diagnostic: Box::new(ProviderProtocolDiagnostic {
                http_status: Some(200),
                error_type: None,
                event_type: "message_stop",
                block_type: Some("tool_use"),
                delta_type: None,
                event_types: vec!["message_start", "message_stop"].into_boxed_slice(),
                open_tool_blocks: 1,
                stop_reason: Some("tool_use"),
                stop_seen: true,
                anthropic_tool_use_start: None,
            }),
            source: None,
        };

        assert_eq!(
            error.to_string(),
            "The provider returned an unexpected response. Try again in a moment."
        );
        assert_eq!(
            format!("{error:?}"),
            "ProtocolDiagnostic { http_status: Some(200), error_type: None, event_type: \"message_stop\", block_type: Some(\"tool_use\"), delta_type: None, event_types: [\"message_start\", \"message_stop\"], open_tool_blocks: 1, stop_reason: Some(\"tool_use\"), stop_seen: true, anthropic_tool_use_start: None, source: None }"
        );
    }

    #[test]
    fn provider_errors_map_to_retry_classes_without_exposing_raw_details() {
        assert_eq!(
            ProviderError::MissingOAuthProfile.failure_kind(),
            FailureKind::Authentication
        );
        assert_ne!(
            ProviderError::MissingOAuthProfile,
            ProviderError::Authentication
        );
        assert_eq!(
            ProviderError::Authentication.to_string(),
            "Hull could not verify your provider sign-in. Check your credentials in Settings, then try again."
        );
        assert_eq!(
            ProviderError::Authentication.failure_kind(),
            FailureKind::Authentication
        );
        assert_eq!(
            ProviderError::RateLimited {
                retry_after: Some(Duration::MAX)
            }
            .failure_kind(),
            FailureKind::RateLimited
        );
        assert_eq!(
            ProviderError::Transient.failure_kind(),
            FailureKind::Transient
        );
        assert_eq!(
            ProviderError::InvalidRequest.failure_kind(),
            FailureKind::InvalidRequest
        );
        assert_eq!(
            ProviderError::ContextWindowExceeded.failure_kind(),
            FailureKind::ContextWindowExceeded
        );
        assert_eq!(
            ProviderError::ContextWindowExceeded.to_string(),
            "This request is too long for the selected model. Shorten it or choose a model that accepts longer requests."
        );
        assert_eq!(
            format!("{:?}", ProviderError::ContextWindowExceeded),
            "ContextWindowExceeded"
        );
        assert_eq!(
            ProviderError::UnsupportedCapability.failure_kind(),
            FailureKind::UnsupportedCapability
        );
        assert_eq!(
            ProviderError::Cancelled.failure_kind(),
            FailureKind::Cancelled
        );
        assert_eq!(
            ProviderError::MaxTokens {
                max_output_tokens: 256,
            }
            .failure_kind(),
            FailureKind::Other
        );
        assert_eq!(ProviderError::Protocol.failure_kind(), FailureKind::Other);
        assert_eq!(
            ProviderError::Protocol.to_string(),
            "The provider returned an unexpected response. Try again in a moment."
        );
        assert_eq!(
            ProviderError::MaxTokens {
                max_output_tokens: 256,
            }
            .to_string(),
            "The response reached its 256-token limit. Increase the output limit or ask for a shorter response."
        );
    }

    #[test]
    fn http_errors_hide_status_codes_and_provider_field_details() {
        let error = ProviderError::HttpResponse {
            status: 400,
            error_type: "invalid_request_error",
            message: SafeProviderHttpErrorMessage::from_untrusted(Some(
                "messages.0.content.2.type: extra inputs are not permitted",
            )),
            source: Box::new(ProviderError::InvalidRequest),
        };

        assert_eq!(
            error.to_string(),
            "The provider could not complete the request. Check your provider connection, then try again."
        );
        assert!(!error.to_string().contains("HTTP 400"));
        assert!(!error.to_string().contains("messages.0.content.2.type"));
        assert!(StdError::source(&error).is_some());
    }

    #[test]
    fn caused_provider_error_preserves_source_and_safe_classification() {
        let error = ProviderError::with_source(
            ProviderErrorClass::Protocol,
            std::io::Error::other("secret provider response marker"),
        );

        assert_eq!(error, ProviderError::Protocol);
        assert_eq!(error.failure_kind(), FailureKind::Other);
        assert_eq!(
            error.to_string(),
            "The provider returned an unexpected response. Try again in a moment."
        );
        assert!(!format!("{error:?}").contains("secret provider response marker"));

        let source = StdError::source(&error).expect("the typed error source is retained");
        assert!(
            !source
                .to_string()
                .contains("secret provider response marker")
        );
        assert!(
            source
                .source()
                .expect("the original provider cause is chained")
                .to_string()
                .contains("secret provider response marker")
        );
    }
}
