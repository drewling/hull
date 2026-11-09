//! Provider adapters and shared routing types.

mod fallback;
mod model_capabilities;
mod pricing;
mod provider;
mod rate_limit;
mod sse;

pub mod adapters;

pub use fallback::{
    Capability, CapabilityAvailability, CapabilityRequirements, CredentialRef, FailureKind,
    ProviderId, Route, RouteCapabilities, RouteId, parse_retry_after,
};
pub use model_capabilities::{ModelCapabilities, model_capabilities};
pub use pricing::{PRICE_CATALOG_REVISION, calculate_usage_cost};
pub use provider::{
    AnthropicToolIdShape, AnthropicToolIndexShape, AnthropicToolNameMatch,
    AnthropicToolUseStartDiagnostic, Provider, ProviderEffort, ProviderError, ProviderErrorClass,
    ProviderEvent, ProviderFuture, ProviderProtocolDiagnostic, ProviderRateLimitWindow,
    ProviderRequest, ProviderSearchResult, ProviderStream, RateLimitWindowKind,
    SafeProviderHttpErrorMessage,
};
pub use sse::{SseDecoder, SseError};

#[cfg(test)]
mod tests {
    use super::{CredentialRef, ProviderId, Route, RouteCapabilities, RouteId};

    #[test]
    fn route_keeps_endpoint_and_model_identity() {
        let candidate = Route::new(
            RouteId::from("primary"),
            ProviderId::from("alpha"),
            "https://user:secret@example.com/v1?token=private",
            "model-a",
            Some(CredentialRef::from("credential-secret")),
            RouteCapabilities::default(),
        );
        assert_eq!(
            candidate.endpoint(),
            "https://user:secret@example.com/v1?token=private"
        );
        assert_eq!(candidate.model, "model-a");

        let diagnostic = format!("{candidate:?}");
        assert!(!diagnostic.contains("https://user:secret@example.com"));
        assert!(!diagnostic.contains("token=private"));
        assert!(!diagnostic.contains("credential-secret"));
        assert!(diagnostic.contains("[REDACTED]"));
    }

    #[test]
    fn sse_decoder_handles_chunked_crlf_and_joins_data_lines() {
        let mut decoder = super::SseDecoder::default();

        assert_eq!(
            decoder
                .push(b": keepalive\r\ndata: {\"type\":\r\n")
                .unwrap(),
            Vec::<String>::new()
        );
        let events = decoder
            .push(b"data: \"response.completed\"}\r\ndata: tail\r\n\r\n")
            .unwrap();

        assert_eq!(events, ["{\"type\":\n\"response.completed\"}\ntail"]);
    }

    #[test]
    fn retry_after_preserves_seconds_and_http_date_delays() {
        use std::time::{Duration, UNIX_EPOCH};

        let now = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        assert_eq!(
            super::parse_retry_after("12", now),
            Some(Duration::from_secs(12))
        );

        let later = now + Duration::from_secs(25);
        assert_eq!(
            super::parse_retry_after(&httpdate::fmt_http_date(later), now),
            Some(Duration::from_secs(25))
        );
        assert_eq!(
            super::parse_retry_after(&httpdate::fmt_http_date(now - Duration::from_secs(25)), now),
            Some(Duration::ZERO)
        );
        assert_eq!(super::parse_retry_after("not-a-date", now), None);
    }

    #[test]
    fn sse_decoder_rejects_a_truncated_event_at_end_of_stream() {
        let mut decoder = super::SseDecoder::default();
        decoder
            .push(b"data: {\"type\":\"response.completed\"}\n")
            .unwrap();

        assert_eq!(decoder.finish(), Err(super::SseError::TruncatedEvent));
    }
}
