use hull_providers::{FailureKind, ProviderError};

pub(super) fn provider_error_class(error: &ProviderError) -> &'static str {
    match error {
        ProviderError::Authentication => "authentication",
        ProviderError::CredentialStateUnavailable => "credential_state_unavailable",
        ProviderError::RateLimited { .. } => "rate_limited",
        ProviderError::Transient => "transient",
        ProviderError::ConnectionDropped { .. } => {
            error.connection_failure().unwrap_or("connection_closed")
        }
        ProviderError::TimedOut { .. } => "timed_out",
        ProviderError::StreamEnded {
            after_activity: false,
        } => "stream_ended_before_output",
        ProviderError::StreamEnded {
            after_activity: true,
        } => "stream_ended_after_output",
        ProviderError::StreamEndedDuringToolCall => "stream_ended_during_tool_call",
        ProviderError::MalformedToolCall => "malformed_tool_call",
        ProviderError::IncompleteResponse => "incomplete_response",
        ProviderError::MalformedResponse => "malformed_response",
        ProviderError::UnfinishedToolCall => "unfinished_tool_call",
        ProviderError::InvalidRequest => "invalid_request",
        ProviderError::UnsupportedCapability | ProviderError::UnsupportedFile => {
            "unsupported_capability"
        }
        ProviderError::Cancelled => "cancelled",
        ProviderError::MaxTokens { .. } => "max_tokens",
        ProviderError::Protocol => "protocol",
        ProviderError::HttpResponse { .. } => "http_response",
        ProviderError::Reported { source, .. } => match source.as_ref() {
            ProviderError::Protocol => "unknown_provider_error",
            source => provider_error_class(source),
        },
        ProviderError::Caused { kind, .. } => match kind {
            FailureKind::Authentication => "authentication",
            FailureKind::InvalidRequest => "invalid_request",
            FailureKind::Transient => "transient",
            _ => "protocol",
        },
        _ => "other",
    }
}
