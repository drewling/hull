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
#[derive(Clone, Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ProviderError {
    #[error("provider authentication failed")]
    Authentication,
    #[error("provider credential state is unavailable")]
    CredentialStateUnavailable,
    #[error("provider rate limited the request")]
    RateLimited { retry_after: Option<Duration> },
    #[error("provider request failed temporarily")]
    Transient,
    #[error("provider rejected the request")]
    InvalidRequest,
    #[error("provider route does not support a requested capability")]
    UnsupportedCapability,
    #[error("provider request was cancelled")]
    Cancelled,
    #[error("provider output truncated at max_tokens")]
    MaxTokens,
    #[error("provider returned an invalid response")]
    Protocol,
    #[error(
        "provider response protocol error at http_status={http_status:?}, error_type={error_type:?}, event={event_type}, block={block_type:?}, delta={delta_type:?}, events={event_types:?}, open_tool_blocks={open_tool_blocks}, stop_reason={stop_reason:?}, stop_seen={stop_seen}"
    )]
    ProtocolDiagnostic {
        http_status: Option<u16>,
        error_type: Option<&'static str>,
        event_type: &'static str,
        block_type: Option<&'static str>,
        delta_type: Option<&'static str>,
        event_types: Box<[&'static str]>,
        open_tool_blocks: usize,
        stop_reason: Option<&'static str>,
        stop_seen: bool,
        #[source]
        source: Option<ProviderErrorSource>,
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
        source: ProviderErrorSource,
    },
}

/// Safe classification for a provider failure that also retains its typed source.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProviderErrorClass {
    Authentication,
    CredentialStateUnavailable,
    InvalidRequest,
    Protocol,
}

impl fmt::Display for ProviderErrorClass {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Authentication => "provider authentication failed",
            Self::CredentialStateUnavailable => "provider credential state is unavailable",
            Self::InvalidRequest => "provider rejected the request",
            Self::Protocol => "provider returned an invalid response",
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
            source: ProviderErrorSource::new(source),
        }
    }

    /// Adds an original cause to a safe protocol diagnostic without changing its public details.
    #[must_use]
    pub(crate) fn with_protocol_diagnostic_source(self, source: ProviderErrorSource) -> Self {
        match self {
            Self::ProtocolDiagnostic {
                http_status,
                error_type,
                event_type,
                block_type,
                delta_type,
                event_types,
                open_tool_blocks,
                stop_reason,
                stop_seen,
                ..
            } => Self::ProtocolDiagnostic {
                http_status,
                error_type,
                event_type,
                block_type,
                delta_type,
                event_types,
                open_tool_blocks,
                stop_reason,
                stop_seen,
                source: Some(source),
            },
            other => other,
        }
    }
}

impl ProviderErrorClass {
    const fn failure_kind(self) -> FailureKind {
        match self {
            Self::Authentication => FailureKind::Authentication,
            Self::CredentialStateUnavailable | Self::Protocol => FailureKind::Other,
            Self::InvalidRequest => FailureKind::InvalidRequest,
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
                | (Self::InvalidRequest, ProviderError::InvalidRequest)
                | (Self::Protocol, ProviderError::Protocol)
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
                Self::ProtocolDiagnostic {
                    http_status,
                    error_type,
                    event_type,
                    block_type,
                    delta_type,
                    event_types,
                    open_tool_blocks,
                    stop_reason,
                    stop_seen,
                    ..
                },
                Self::ProtocolDiagnostic {
                    http_status: other_status,
                    error_type: other_error,
                    event_type: other_event,
                    block_type: other_block,
                    delta_type: other_delta,
                    event_types: other_events,
                    open_tool_blocks: other_open,
                    stop_reason: other_reason,
                    stop_seen: other_seen,
                    ..
                },
            ) => {
                http_status == other_status
                    && error_type == other_error
                    && event_type == other_event
                    && block_type == other_block
                    && delta_type == other_delta
                    && event_types == other_events
                    && open_tool_blocks == other_open
                    && stop_reason == other_reason
                    && stop_seen == other_seen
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
            Self::Authentication => FailureKind::Authentication,
            Self::CredentialStateUnavailable => FailureKind::Other,
            Self::RateLimited { .. } => FailureKind::RateLimited,
            Self::Transient => FailureKind::Transient,
            Self::InvalidRequest => FailureKind::InvalidRequest,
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{CapabilityAvailability, Provider, ProviderEvent, ProviderRequest, ProviderStream};
    use futures_util::{StreamExt, stream};
    use hull_core::{AttemptId, ProviderCallId, RunId};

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
                        cache_read: 0,
                        cache_write: 0,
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
        let request = ProviderRequest::new(
            RunId::new(),
            AttemptId::new(),
            route,
            Vec::new(),
            Vec::new(),
            None,
        );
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
    fn provider_errors_map_to_retry_classes_without_exposing_raw_details() {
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
            ProviderError::UnsupportedCapability.failure_kind(),
            FailureKind::UnsupportedCapability
        );
        assert_eq!(
            ProviderError::Cancelled.failure_kind(),
            FailureKind::Cancelled
        );
        assert_eq!(ProviderError::MaxTokens.failure_kind(), FailureKind::Other);
        assert_eq!(
            ProviderError::MaxTokens.to_string(),
            "provider output truncated at max_tokens"
        );
        assert_eq!(ProviderError::Protocol.failure_kind(), FailureKind::Other);
        assert_eq!(
            ProviderError::Protocol.to_string(),
            "provider returned an invalid response"
        );
    }

    #[test]
    fn caused_provider_error_preserves_source_and_safe_classification() {
        let error = ProviderError::with_source(
            ProviderErrorClass::Protocol,
            std::io::Error::other("secret provider response marker"),
        );

        assert_eq!(error, ProviderError::Protocol);
        assert_eq!(error.failure_kind(), FailureKind::Other);
        assert_eq!(error.to_string(), "provider returned an invalid response");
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
