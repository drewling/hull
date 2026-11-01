use futures_util::Stream;
use hull_core::{AttemptId, Message, RunId, TokenUsage, ToolSchema};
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

/// Immutable, attempt-scoped input for one generation request.
///
/// This type deliberately does not implement `Debug`: message content and tool schemas may be
/// sensitive. The route's custom Debug implementation redacts its endpoint and credential.
pub struct ProviderRequest {
    run: RunId,
    attempt: AttemptId,
    route: Route,
    messages: Vec<Message>,
    tools: Vec<ToolSchema>,
    max_output_tokens: Option<u32>,
    effort: Option<ProviderEffort>,
}

impl ProviderRequest {
    #[must_use]
    pub const fn new(
        run: RunId,
        attempt: AttemptId,
        route: Route,
        messages: Vec<Message>,
        tools: Vec<ToolSchema>,
        max_output_tokens: Option<u32>,
    ) -> Self {
        Self {
            run,
            attempt,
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
    pub const fn run(&self) -> RunId {
        self.run
    }

    #[must_use]
    pub const fn attempt(&self) -> AttemptId {
        self.attempt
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
    #[error("provider authentication failed")]
    Authentication,
    #[error(
        "no saved sign-in profile for this OAuth route; use hull auth login with its provider and route, or connect it in Settings, then retry"
    )]
    MissingOAuthProfile,
    #[error("provider credential state is unavailable")]
    CredentialStateUnavailable,
    #[error(
        "provider credential is unavailable; unlock Keychain or approve Hull access, then retry"
    )]
    KeychainAccessDenied,
    #[error("provider rate limited the request")]
    RateLimited { retry_after: Option<Duration> },
    #[error("provider request failed temporarily")]
    Transient,
    #[error("provider rejected the request")]
    InvalidRequest,
    #[error("provider input exceeds the model context window")]
    ContextWindowExceeded,
    #[error("provider route does not support a requested capability")]
    UnsupportedCapability,
    #[error("provider request was cancelled")]
    Cancelled,
    #[error("provider output truncated at max_tokens")]
    MaxTokens,
    #[error("provider returned an invalid response")]
    Protocol,
    #[error("{diagnostic}")]
    ProtocolDiagnostic {
        diagnostic: Box<ProviderProtocolDiagnostic>,
        #[source]
        source: Option<Box<ProviderErrorSource>>,
    },
    #[error("provider returned HTTP {status} ({error_type})")]
    HttpResponse {
        status: u16,
        error_type: &'static str,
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
}

impl fmt::Display for ProviderProtocolDiagnostic {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "provider response protocol error at http_status={:?}, error_type={:?}, event={}, block={:?}, delta={:?}, events={:?}, open_tool_blocks={}, stop_reason={:?}, stop_seen={}",
            self.http_status,
            self.error_type,
            self.event_type,
            self.block_type,
            self.delta_type,
            self.event_types,
            self.open_tool_blocks,
            self.stop_reason,
            self.stop_seen
        )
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
            Self::Authentication => "provider authentication failed",
            Self::CredentialStateUnavailable => "provider credential state is unavailable",
            Self::KeychainAccessDenied => {
                "provider credential is unavailable; unlock Keychain or approve Hull access, then retry"
            }
            Self::InvalidRequest => "provider rejected the request",
            Self::Protocol => "provider returned an invalid response",
            Self::Transient => "provider request failed temporarily",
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
            }
            (
                Self::HttpResponse {
                    status,
                    error_type,
                    source,
                },
                Self::HttpResponse {
                    status: other_status,
                    error_type: other_type,
                    source: other_source,
                },
            ) => status == other_status && error_type == other_type && source == other_source,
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
            Self::MaxTokens => formatter.write_str("MaxTokens"),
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
                .field("source", source)
                .finish(),
            Self::HttpResponse {
                status,
                error_type,
                source,
            } => formatter
                .debug_struct("HttpResponse")
                .field("status", status)
                .field("error_type", error_type)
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

    /// Returns `Some` only for an OAuth-backed route. `Ok(None)` means no saved session, while an
    /// error means credential state could not be read and must not be treated as signed out.
    fn oauth_session_expires_at(
        &self,
        _route: &Route,
    ) -> Option<ProviderFuture<'_, Result<Option<u64>, ProviderError>>> {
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
            Self::MaxTokens | Self::Protocol | Self::ProtocolDiagnostic { .. } => {
                FailureKind::Other
            }
            Self::HttpResponse { source, .. } => source.failure_kind(),
            Self::Caused { class, .. } => class.failure_kind(),
        }
    }
}
