use futures_util::Stream;
use hull_core::{Message, Role, TokenUsage, ToolSchema};
use std::{error::Error as StdError, fmt, future::Future, pin::Pin, sync::Arc, time::Duration};
use tokio_util::sync::CancellationToken;

use crate::{FailureKind, Route};

/// Provider-reported generation effort wire value.
pub type ProviderEffort = String;

/// Whether an adapter's successful model response exhausts its provider pagination protocol.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ModelListCompleteness {
    /// The adapter followed its pagination protocol until the provider reported no next page.
    Complete,
    /// The adapter cannot claim that its response contains every available model.
    Incomplete,
}

/// Account-specific model details returned by a provider.
#[derive(Clone, Debug, Eq, PartialEq, serde::Deserialize, serde::Serialize)]
pub struct ProviderModel {
    pub id: String,
    pub display_name: Option<String>,
    pub context_window_tokens: Option<u32>,
    pub max_output_tokens: Option<u32>,
    pub pricing: Option<ProviderModelPricing>,
    #[serde(default)]
    pub supported_efforts: Vec<String>,
    /// Faster service tiers the provider offers this account for the model.
    #[serde(default)]
    pub speeds: Vec<ProviderSpeed>,
    /// Whether the model takes image input, when the provider lists its input types.
    #[serde(default)]
    pub accepts_images: Option<bool>,
}

/// One faster service tier: the wire value and the provider's name for it.
#[derive(Clone, Debug, Eq, PartialEq, serde::Deserialize, serde::Serialize)]
pub struct ProviderSpeed {
    pub id: String,
    pub name: String,
}

/// Exact provider-reported USD per-token prices, when available.
#[derive(Clone, Debug, Eq, PartialEq, serde::Deserialize, serde::Serialize)]
pub struct ProviderModelPricing {
    pub input: Option<String>,
    pub output: Option<String>,
    pub cache_read: Option<String>,
    pub cache_write: Option<String>,
}

/// Models returned by one configured provider route.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProviderModelList {
    pub models: Vec<ProviderModel>,
    pub completeness: ModelListCompleteness,
    /// Host of the final successful HTTP response, if observed.
    pub source_host: Option<String>,
    /// Status of the final successful HTTP response, if observed.
    pub http_status: Option<u16>,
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

/// A source returned by a provider's native web-search service.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProviderSearchResult {
    pub title: String,
    pub url: String,
    pub snippet: String,
}

/// What a provider accepts for each image in one request.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ImageLimits {
    /// Image size in bytes, before base64.
    pub max_bytes: usize,
    /// Combined raw bytes of all images and files, before base64.
    pub attachment_budget: Option<usize>,
    /// How an image's input tokens follow from its size: it is scaled to at most `MAX_SIDE`
    /// pixels, costs one patch per started `patch_side` square up to `max_patches`, and each
    /// patch costs `percent_per_patch` hundredths of a token.
    patch_side: u32,
    max_patches: u32,
    percent_per_patch: u32,
}

/// Serialized body bytes Claude accepts in one request.
pub(crate) const CLAUDE_REQUEST_BYTES: usize = 32_000_000;
/// Raw attachment bytes one Claude request may carry: about 29 MB as base64.
const CLAUDE_ATTACHMENT_BUDGET: usize = 22_000_000;
// However many images a request carries, together they stay inside the budget, and the budget
// as base64 leaves room in the request for text.
const _: () = assert!(ImageLimits::claude(4).max_bytes * 4 <= CLAUDE_ATTACHMENT_BUDGET);
const _: () = assert!(CLAUDE_ATTACHMENT_BUDGET.div_ceil(3) * 4 < CLAUDE_REQUEST_BYTES);
const _: () = assert!(ImageLimits::claude(1).max_bytes == 7_500_000);

impl ImageLimits {
    /// The longest side sent to any provider. Claude scales larger images down to this before
    /// the model sees them, and it is inside every provider's own limit.
    pub const MAX_SIDE: u32 = 2_576;

    /// <https://developers.openai.com/api/docs/guides/images-vision>
    pub const OPENAI: Self = Self {
        max_bytes: usize::MAX,
        attachment_budget: None,
        patch_side: 32,
        max_patches: 10_000,
        percent_per_patch: 120,
    };

    /// Claude's limits for each image in a request that sends `image_count` of them. Images from
    /// history and tool results count too.
    /// <https://platform.claude.com/docs/en/build-with-claude/vision#request-limits>
    #[must_use]
    pub const fn claude(image_count: usize) -> Self {
        // 10 MB as base64 each, and together under the 32 MB request limit with room for text.
        // The share changes only as the count passes a power of two: resizing an earlier image
        // changes its bytes, and the provider then rereads the conversation instead of its cache.
        let share = CLAUDE_ATTACHMENT_BUDGET / image_count.next_power_of_two();
        Self {
            attachment_budget: Some(CLAUDE_ATTACHMENT_BUDGET),
            max_bytes: if share < 7_500_000 { share } else { 7_500_000 },
            // The high-resolution tier, which costs no less than the standard one.
            patch_side: 28,
            max_patches: 4_784,
            percent_per_patch: 100,
        }
    }

    /// The input tokens one image of this size costs, by the provider's published rule.
    /// <https://platform.claude.com/docs/en/build-with-claude/vision#evaluate-image-size>
    /// <https://developers.openai.com/api/docs/guides/images-vision>
    #[must_use]
    pub fn image_tokens(&self, width: u32, height: u32) -> u32 {
        let long = width.max(height).max(1);
        let billed = long.min(Self::MAX_SIDE);
        let patches = |side: u32| {
            (u64::from(side) * u64::from(billed))
                .div_ceil(u64::from(long) * u64::from(self.patch_side))
        };
        let patches = (patches(width) * patches(height)).min(u64::from(self.max_patches));
        u32::try_from((patches * u64::from(self.percent_per_patch)).div_ceil(100))
            .unwrap_or(u32::MAX)
    }
}

/// Immutable, attempt-scoped input for one generation request.
///
/// This type deliberately does not implement `Debug`: message content and tool schemas may be
/// sensitive. The route's custom Debug implementation redacts its endpoint and credential.
#[derive(Clone)]
pub struct ProviderRequest {
    route: Route,
    messages: Vec<Message>,
    /// Shared so a request and each retry do not copy every tool schema.
    tools: Arc<[ToolSchema]>,
    max_output_tokens: Option<u32>,
    effort: Option<ProviderEffort>,
    images: Vec<(hull_core::ArtifactRef, Arc<[u8]>)>,
    cache_key: Option<String>,
}

impl ProviderRequest {
    #[must_use]
    pub fn new(
        route: Route,
        mut messages: Vec<Message>,
        tools: impl Into<Arc<[ToolSchema]>>,
        max_output_tokens: Option<u32>,
    ) -> Self {
        messages.retain(|message| message.role() != Role::HookNote);
        Self {
            route,
            messages,
            tools: tools.into(),
            max_output_tokens,
            effort: None,
            images: Vec::new(),
            cache_key: None,
        }
    }

    /// Sets a stable, non-secret conversation key that routes requests to a shared prompt cache.
    #[must_use]
    pub fn with_cache_key(mut self, cache_key: impl Into<String>) -> Self {
        self.cache_key = Some(cache_key.into());
        self
    }

    /// Sets an optional provider-supported reasoning effort.
    #[must_use]
    pub fn with_effort(mut self, effort: Option<ProviderEffort>) -> Self {
        self.effort = effort;
        self
    }

    #[must_use]
    pub fn with_images(mut self, images: Vec<(hull_core::ArtifactRef, Arc<[u8]>)>) -> Self {
        self.images = images;
        self
    }

    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn images(&self) -> &[(hull_core::ArtifactRef, Arc<[u8]>)] {
        &self.images
    }

    pub(crate) fn image(
        &self,
        artifact: &hull_core::ArtifactRef,
    ) -> Result<(&str, &[u8]), ProviderError> {
        let stored = match artifact.media_type.as_deref() {
            Some("image/png") => "image/png",
            Some("image/jpeg") => "image/jpeg",
            Some("image/webp") => "image/webp",
            _ => return Err(ProviderError::UnsupportedCapability),
        };
        let bytes = self
            .images
            .iter()
            .find(|(candidate, _)| candidate == artifact)
            .map(|(_, bytes)| &**bytes)
            .ok_or(ProviderError::InvalidRequest)?;
        // The bytes may be a smaller WebP copy of the stored file, so they name the type.
        let media_type = hull_core::image_media_type(bytes).unwrap_or(stored);
        Ok((media_type, bytes))
    }

    pub(crate) fn file(&self, artifact: &hull_core::ArtifactRef) -> Result<&[u8], ProviderError> {
        if artifact.media_type.as_deref() != Some("application/octet-stream") {
            return Err(ProviderError::InvalidRequest);
        }
        self.images
            .iter()
            .find(|(candidate, _)| candidate == artifact)
            .map(|(_, bytes)| &**bytes)
            .ok_or(ProviderError::InvalidRequest)
    }

    /// A text attachment as a prompt text part, or `None` for any other file.
    pub(crate) fn file_text(bytes: &[u8], name: &str) -> Option<String> {
        let text = std::str::from_utf8(bytes)
            .ok()
            .filter(|text| !text.contains('\0'))?;
        Some(format!("Attached file {name}:\n{text}"))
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
    pub fn effort(&self) -> Option<ProviderEffort> {
        self.effort.clone()
    }

    #[must_use]
    pub fn cache_key(&self) -> Option<&str> {
        self.cache_key.as_deref()
    }
}

/// Normalized provider output. Tool arguments remain fragments until the stream emits
/// `ToolCallComplete`; consumers must never dispatch a partial proposal.
#[derive(Clone, PartialEq)]
#[non_exhaustive]
pub enum ProviderEvent {
    TextDelta(String),
    /// A readable piece of the reasoning summary the model shares; never signatures or encrypted data.
    ReasoningSummaryDelta(String),
    /// An opaque reasoning item the provider needs back, in order, with the next tool results.
    ReasoningItem(serde_json::Value),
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
        wire_name: String,
        arguments: serde_json::Value,
    },
    Usage(TokenUsage),
    RateLimitWindow(ProviderRateLimitWindow),
    Completed,
    Incomplete,
}

impl ProviderEvent {
    /// Whether this event has started visible output or a tool call.
    pub fn starts_answer(&self) -> bool {
        match self {
            Self::TextDelta(delta) | Self::ReasoningSummaryDelta(delta) => !delta.is_empty(),
            Self::ToolCallStarted { .. }
            | Self::ToolCallArgumentsDelta { .. }
            | Self::ToolCallComplete { .. } => true,
            _ => false,
        }
    }
}

/// Safe, provider-neutral failure classes for routing and retry decisions.
#[derive(Clone, Debug, thiserror::Error)]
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
    #[error("The provider is receiving too many requests. Wait a moment, then try again.")]
    RateLimited { retry_after: Option<Duration> },
    #[error(
        "The provider could not complete the request. Check the transcript, then send a message here to continue."
    )]
    Transient,
    #[error(
        "The provider request timed out. Check the transcript, then send a message here to continue."
    )]
    TimedOut {
        #[source]
        source: Option<Box<ProviderErrorSource>>,
    },
    /// The connection closed or was reset before the provider's response was complete.
    #[error(
        "The connection to the provider dropped. Check your network, then send a message here to continue."
    )]
    ConnectionDropped {
        #[source]
        source: Box<ProviderErrorSource>,
    },
    #[error("The provider is temporarily unavailable. Try again in {} seconds.", .retry_after.as_secs().max(1))]
    ServiceUnavailable { retry_after: Duration },
    #[error(
        "The provider connection ended {}. Check the transcript, then send a message here to continue.",
        if *after_activity { "before the response was complete" } else { "before it sent output" }
    )]
    StreamEnded { after_activity: bool },
    #[error(
        "The provider connection ended during a tool call. Check the transcript, then send a message here to continue."
    )]
    StreamEndedDuringToolCall,
    #[error(
        "The provider sent a malformed event while streaming the response. Check the transcript, then send a message here to continue."
    )]
    MalformedResponse,
    #[error(
        "The provider sent an invalid tool call while streaming the response. Check earlier tool results, then send a message here to continue."
    )]
    MalformedToolCall,
    #[error(
        "The provider marked the response incomplete. Check the transcript, then send a message here to continue."
    )]
    IncompleteResponse,
    #[error(
        "The provider ended the response with an unfinished tool call. Check the transcript, then send a message here to continue."
    )]
    UnfinishedToolCall,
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
    #[error("This provider can’t accept this file. Choose another provider or file.")]
    UnsupportedFile,
    #[error("The provider refused the request.")]
    Refused,
    #[error("The provider request was canceled.")]
    Cancelled,
    #[error(
        "The response reached its {limit}. Increase the output limit or ask for a shorter response.",
        limit = if *max_output_tokens == 0 { "output limit".to_owned() } else { format!("{max_output_tokens}-token limit") }
    )]
    MaxTokens { max_output_tokens: u32 },
    #[error(
        "The provider returned an unexpected response. Check the transcript, then send a message here to continue."
    )]
    Protocol,
    #[error("Hull could not identify the ChatGPT account. Sign in again.")]
    CodexAccountUnavailable,
    #[error(
        "The model catalog exceeds Hull’s limit of 10,000 pages or 16 MiB of model IDs and page links."
    )]
    ModelCatalogLimit,
    /// An HTTP error response with the provider's own message, scrubbed and dropped when it
    /// echoes the request's secret. HTTP 429 also says when to try again.
    #[error("The provider returned HTTP {status}{}", message_suffix(.message))]
    HttpResponse {
        status: u16,
        message: Option<String>,
        #[source]
        source: Box<Self>,
    },
    /// An error event inside an accepted response stream, with the provider's own message,
    /// scrubbed like an HTTP error message. `source` keeps the category recovery acts on.
    #[error("The provider reported an error: {message}")]
    Reported {
        message: String,
        #[source]
        source: Box<Self>,
    },
    #[error("{}", caused_message(*.kind))]
    Caused {
        kind: FailureKind,
        #[source]
        source: Box<ProviderErrorSource>,
    },
}

fn message_suffix(message: &Option<String>) -> String {
    message.as_deref().map_or_else(
        || ". Check your provider connection, then try again.".to_owned(),
        |message| format!(": {message}"),
    )
}

const fn caused_message(kind: FailureKind) -> &'static str {
    match kind {
        FailureKind::Authentication => {
            "Hull could not verify your provider sign-in. Check your credentials in Settings, then try again."
        }
        FailureKind::InvalidRequest => {
            "The provider could not accept this request. Check your provider settings, then try again."
        }
        FailureKind::Transient => {
            "The provider could not complete the request. Check the transcript, then send a message here to continue."
        }
        _ => {
            "The provider returned an unexpected response. Check the transcript, then send a message here to continue."
        }
    }
}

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

#[derive(Debug, thiserror::Error)]
#[error("OAuth refresh rejected")]
struct OAuthRefreshFailure;

impl ProviderError {
    /// Keep the status and guidance in chat history, never provider-supplied prose.
    #[must_use]
    pub fn response_reason(&self) -> String {
        let cause = self.response_cause();
        let reason = match cause {
            Self::RateLimited {
                retry_after: Some(wait),
            } => format!(
                "Rate limited. Try again in {} seconds.",
                wait.as_secs().max(1)
            ),
            // An error event Hull cannot classify, such as spent credit, is not an unreadable
            // response: carrying on is no way past it.
            Self::Protocol if matches!(self, Self::Reported { .. }) => {
                "The provider reported an error Hull does not recognize. Check your provider account, then try again.".to_owned()
            }
            _ => cause.to_string(),
        };
        match self {
            Self::HttpResponse { status, .. } => {
                format!("The provider returned HTTP {status}. {reason}")
            }
            _ => reason,
        }
    }

    /// Whether sending "Continue" can get past the failure with this
    /// [`Self::response_reason`]. Runs keep only the reason, so deciding from it gives live and
    /// reopened chats the same answer.
    #[must_use]
    pub fn reason_continues(reason: &str) -> bool {
        let http = reason
            .strip_prefix("The provider returned HTTP ")
            .and_then(|rest| rest.split_once(". "));
        let cause = http.map_or(reason, |(_, cause)| cause);
        cause.starts_with("Rate limited.")
            || cause.starts_with("The provider is temporarily unavailable.")
            // With a status, this text is a refusal such as HTTP 402.
            || (http.is_none() && cause == Self::Protocol.to_string())
            || [
                Self::RateLimited { retry_after: None },
                Self::Transient,
                Self::TimedOut { source: None },
                Self::connection_dropped(fmt::Error),
                Self::StreamEnded { after_activity: false },
                Self::StreamEnded { after_activity: true },
                Self::StreamEndedDuringToolCall,
                Self::MalformedResponse,
                Self::MalformedToolCall,
                Self::IncompleteResponse,
                Self::UnfinishedToolCall,
            ]
            .iter()
            .any(|error| cause == error.to_string())
    }

    /// The typed cause, without HTTP or stream text supplied by the provider.
    #[must_use]
    pub fn response_cause(&self) -> &Self {
        match self {
            Self::HttpResponse { source, .. } | Self::Reported { source, .. } => {
                source.response_cause()
            }
            _ => self,
        }
    }

    /// Marks an HTTP response as an error from an OAuth token refresh.
    #[must_use]
    pub fn oauth_refresh_error(status: u16, message: Option<String>) -> Self {
        Self::HttpResponse {
            status,
            message,
            source: Box::new(Self::with_source(
                FailureKind::Authentication,
                OAuthRefreshFailure,
            )),
        }
    }

    /// Whether this HTTP response came from an OAuth refresh, not the catalog request.
    #[must_use]
    pub fn is_oauth_refresh_error(&self) -> bool {
        matches!(
            self,
            Self::HttpResponse { source, .. }
                if matches!(
                    source.as_ref(),
                    Self::Caused {
                        kind: FailureKind::Authentication,
                        source,
                    } if source.source().is_some_and(|cause| cause.is::<OAuthRefreshFailure>())
                )
        )
    }

    /// Wraps an underlying error with a safe class; the source is never rendered.
    #[must_use]
    pub fn with_source<E>(kind: FailureKind, source: E) -> Self
    where
        E: StdError + Send + Sync + 'static,
    {
        Self::Caused {
            kind,
            source: Box::new(ProviderErrorSource::new(source)),
        }
    }

    /// How a connection failed, from the error types alone: never the URL, request or
    /// credentials.
    #[must_use]
    pub fn connection_failure(&self) -> Option<&'static str> {
        let Self::ConnectionDropped { source } = self else {
            return None;
        };
        let mut cause = source.source();
        while let Some(error) = cause {
            match error
                .downcast_ref::<std::io::Error>()
                .map(std::io::Error::kind)
            {
                Some(std::io::ErrorKind::ConnectionReset) => return Some("connection_reset"),
                _ => cause = error.source(),
            }
        }
        Some("connection_closed")
    }

    pub(crate) fn connection_dropped<E>(source: E) -> Self
    where
        E: StdError + Send + Sync + 'static,
    {
        Self::ConnectionDropped {
            source: Box::new(ProviderErrorSource::new(source)),
        }
    }

    pub(crate) fn timed_out_with_source<E>(source: E) -> Self
    where
        E: StdError + Send + Sync + 'static,
    {
        Self::TimedOut {
            source: Some(Box::new(ProviderErrorSource::new(source))),
        }
    }
}

pub trait Provider: Send + Sync {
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

    /// Limits on each image in a request that sends `image_count` of them. `None` means the
    /// provider resizes oversized images itself or its limits are unknown, so they go unchanged.
    fn image_limits(&self, _route: &Route, _image_count: usize) -> Option<ImageLimits> {
        None
    }

    /// Whether `messages` exceed the provider's limit on a separate system-instructions field.
    fn system_instructions_too_long(&self, _messages: &[Message]) -> bool {
        false
    }

    /// Chooses the output limit sent to this provider. `model_max_output_tokens` comes from
    /// Hull's built-in or saved route catalog and is absent for an unknown model.
    fn request_output_limit(
        &self,
        configured: Option<u32>,
        _model_max_output_tokens: Option<u32>,
    ) -> Option<u32> {
        configured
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

    /// Lists models exposed by this configured route and reports only guaranteed pagination
    /// completeness. Unsupported adapters return an error.
    fn list_models(
        &self,
        _route: &Route,
        _cancellation: CancellationToken,
    ) -> ProviderFuture<'_, Result<ProviderModelList, ProviderError>> {
        Box::pin(async { Err(ProviderError::UnsupportedCapability) })
    }

    fn stream(
        &self,
        request: ProviderRequest,
        cancellation: CancellationToken,
    ) -> ProviderFuture<'_, Result<ProviderStream, ProviderError>>;
}

impl ProviderError {
    /// Whether a local credential source failed before provider dispatch.
    #[must_use]
    pub fn is_local_credential_failure(&self) -> bool {
        matches!(self, Self::Caused { source, .. } if source.source().is_some_and(|cause| cause.is::<crate::adapters::AuthError>()))
    }

    /// Converts a safe provider error class into the retry-policy class.
    #[must_use]
    pub fn failure_kind(&self) -> FailureKind {
        match self {
            Self::Authentication | Self::MissingOAuthProfile => FailureKind::Authentication,
            Self::CredentialStateUnavailable => FailureKind::Other,
            Self::RateLimited { .. } => FailureKind::RateLimited,
            Self::Transient
            | Self::ConnectionDropped { .. }
            | Self::TimedOut { .. }
            | Self::ServiceUnavailable { .. }
            | Self::StreamEnded { .. }
            | Self::StreamEndedDuringToolCall => FailureKind::Transient,
            Self::InvalidRequest => FailureKind::InvalidRequest,
            Self::ContextWindowExceeded => FailureKind::ContextWindowExceeded,
            Self::UnsupportedCapability | Self::UnsupportedFile => {
                FailureKind::UnsupportedCapability
            }
            Self::Cancelled => FailureKind::Cancelled,
            Self::MaxTokens { .. }
            | Self::Protocol
            | Self::MalformedResponse
            | Self::MalformedToolCall
            | Self::IncompleteResponse
            | Self::UnfinishedToolCall
            | Self::CodexAccountUnavailable
            | Self::ModelCatalogLimit
            | Self::Refused => FailureKind::Other,
            Self::HttpResponse { source, .. } | Self::Reported { source, .. } => {
                source.failure_kind()
            }
            Self::Caused { kind, .. } => *kind,
        }
    }
}

#[cfg(test)]
mod tests;
