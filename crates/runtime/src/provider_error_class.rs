use hull_providers::{FailureKind, ProviderError};

pub(super) fn provider_error_class(error: &ProviderError) -> &'static str {
    match error {
        ProviderError::Authentication => "authentication",
        ProviderError::CredentialStateUnavailable => "credential_state_unavailable",
        ProviderError::RateLimited { .. } => "rate_limited",
        ProviderError::Transient => "transient",
        ProviderError::StreamEnded => "stream_ended",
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
        ProviderError::Reported { source, .. } => provider_error_class(source),
        ProviderError::Caused { kind, .. } => match kind {
            FailureKind::Authentication => "authentication",
            FailureKind::InvalidRequest => "invalid_request",
            FailureKind::Transient => "transient",
            _ => "protocol",
        },
        _ => "other",
    }
}
