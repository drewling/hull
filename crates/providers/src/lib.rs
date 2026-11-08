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
    fn retry_after_parses_delta_seconds_and_http_dates_with_bounds() {
        use std::time::{Duration, UNIX_EPOCH};

        let now = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        assert_eq!(
            super::parse_retry_after("12", now),
            Some(Duration::from_secs(12))
        );
        assert_eq!(
            super::parse_retry_after(" 12 ", now),
            Some(Duration::from_secs(12))
        );
        assert_eq!(
            super::parse_retry_after("999999999999999999999999", now),
            Some(Duration::from_secs(u64::MAX))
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
    fn sse_decoder_strips_a_leading_bom_even_when_split_across_chunks() {
        let mut decoder = super::SseDecoder::default();

        assert_eq!(decoder.push(b"\xef\xbb").unwrap(), Vec::<String>::new());
        assert_eq!(decoder.push(b"\xbfdata: first\n\n").unwrap(), ["first"]);
    }

    #[test]
    fn sse_decoder_retains_the_invalid_utf8_source() {
        use std::error::Error;

        let mut decoder = super::SseDecoder::default();
        let error = decoder.push(b"data: \xff\n\n").unwrap_err();

        assert_eq!(error.to_string(), "SSE field is not valid UTF-8");
        assert!(Error::source(&error).is_some());
    }

    #[test]
    fn sse_decoder_handles_many_short_events_in_one_chunk_within_a_time_bound() {
        use std::time::{Duration, Instant};

        let mut decoder = super::SseDecoder::default();
        let mut chunk = String::with_capacity(9 * 250_000);
        for _ in 0..250_000 {
            chunk.push_str("data: x\n\n");
        }

        let started = Instant::now();
        let events = decoder.push(chunk.as_bytes()).unwrap();
        let elapsed = started.elapsed();

        assert_eq!(events.len(), 250_000);
        assert!(
            elapsed < Duration::from_secs(5),
            "decoding 250,000 short SSE events took {elapsed:?}"
        );
    }

    #[test]
    fn sse_decoder_rejects_an_unterminated_event_at_end_of_stream() {
        let mut decoder = super::SseDecoder::default();
        decoder
            .push(b"data: {\"type\":\"response.completed\"}\n")
            .unwrap();

        assert_eq!(decoder.finish(), Err(super::SseError::TruncatedEvent));
    }

    #[test]
    fn sse_decoder_rejects_a_line_over_the_configured_limit() {
        let mut decoder = super::SseDecoder::default();
        let line = vec![b'a'; 1024 * 1024 + 1];

        assert_eq!(decoder.push(&line), Err(super::SseError::LineTooLarge));
    }

    #[test]
    fn sse_decoder_rejects_an_event_over_the_configured_limit() {
        let mut decoder = super::SseDecoder::default();
        let data = vec![b'a'; 1024 * 1024 - 6];
        let mut line = b"data: ".to_vec();
        line.extend_from_slice(&data);
        line.push(b'\n');

        for _ in 0..4 {
            decoder.push(&line).unwrap();
        }

        assert_eq!(
            decoder.push(b"data: 1234567890123456789012\n"),
            Err(super::SseError::EventTooLarge)
        );
    }
}
