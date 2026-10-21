use futures_util::Stream;
use hull_core::{AttemptId, Message, RunId, TokenUsage, ToolSchema};
use std::{future::Future, pin::Pin, time::Duration};
use tokio_util::sync::CancellationToken;

use crate::{CapabilityAvailability, Route};

/// Boxed future used to keep [`Provider`] object-safe without an async-trait dependency.
pub type ProviderFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// A provider response stream. Events are emitted only after their wire event is complete.
pub type ProviderStream = Pin<Box<dyn Stream<Item = Result<ProviderEvent, ProviderError>> + Send>>;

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
        }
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
    Completed,
    Incomplete,
}

/// Safe, provider-neutral failure classes for routing and retry decisions.
#[derive(Clone, Debug, Eq, PartialEq, thiserror::Error)]
#[non_exhaustive]
pub enum ProviderError {
    #[error("provider authentication failed")]
    Authentication,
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
    #[error("provider returned an invalid response")]
    Protocol,
}

/// Provider adapter boundary. Implementations are immutable and may be shared across routes.
pub trait Provider: Send + Sync {
    fn capabilities(&self, route: &Route) -> CapabilityAvailability;

    fn stream(
        &self,
        request: ProviderRequest,
        cancellation: CancellationToken,
    ) -> ProviderFuture<'_, Result<ProviderStream, ProviderError>>;
}
