//! Provider adapters and shared routing types.

mod catalog;
mod provider;
mod rate_limit;
mod route;
mod route_config;
mod route_resolver;
mod sse;
#[cfg(feature = "test-support")]
mod test_support;

pub mod adapters;

pub use catalog::{
    DEFAULT_ANTHROPIC_MODEL, DEFAULT_OPENAI_MODEL, ModelInfo, PRICE_CATALOG_REVISION,
    calculate_usage_cost, model_info, model_info_for, models_for_provider,
};
pub use provider::{
    ModelListCompleteness, Provider, ProviderEffort, ProviderError, ProviderEvent, ProviderFuture,
    ProviderModel, ProviderModelList, ProviderModelPricing, ProviderRateLimitWindow,
    ProviderRequest, ProviderSearchResult, ProviderStream, RateLimitWindowKind,
};
pub(crate) use route::parse_retry_after;
pub use route::{CredentialRef, FailureKind, ProviderId, Route, RouteId};
pub use route_config::{
    DEFAULT_ANTHROPIC_API_ENDPOINT, DEFAULT_OPENAI_API_ENDPOINT, DEFAULT_OPENROUTER_API_ENDPOINT,
    ProviderKind, RouteAuth, RouteEntry, RouteFile, valid_endpoint,
};
pub use route_resolver::{RouteSession, resolve_model_discovery_probe, resolve_route};
pub(crate) use sse::SseDecoder;
#[cfg(feature = "test-support")]
pub mod testing {
    pub use crate::test_support::*;
}

#[cfg(test)]
mod tests {
    use super::{CredentialRef, ProviderId, Route, RouteId};

    #[test]
    fn route_validation_keeps_openrouter_fixture_opt_in() {
        let config = r#"{"default_route":"primary","routes":[{"id":"primary","provider_id":"router","provider":"openrouter","endpoint":"http://127.0.0.1:1234/v1","model":"vendor/model"}]}"#;
        let mut routes: super::RouteFile = serde_json::from_str(config).unwrap();
        assert!(routes.prepare().is_err());
        #[cfg(feature = "test-support")]
        assert!(routes.prepare_loopback_fixture().is_ok());
    }

    #[test]
    fn route_files_ignore_unknown_fields_for_forward_compatibility() {
        let model = super::DEFAULT_OPENAI_MODEL;
        let config = serde_json::json!({
            "default_route": "primary",
            "future_root": {"kept": true},
            "routes": [{
                "id": "primary",
                "provider_id": "alpha",
                "provider": "openai",
                "endpoint": "https://api.openai.com/v1",
                "model": model,
                "future_route": {"kept": true}
            }]
        });
        let mut routes: super::RouteFile = serde_json::from_value(config).unwrap();
        assert!(routes.prepare().is_ok());
        assert_eq!(routes.routes.len(), 1);
    }

    #[test]
    fn route_debug_redacts_configured_secrets() {
        let candidate = Route::new(
            RouteId::from("primary"),
            ProviderId::from("alpha"),
            "https://user:secret@example.com/v1?token=private",
            "model-a",
            Some(CredentialRef::from("credential-secret")),
        );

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

        assert_eq!(decoder.finish(), Err(crate::sse::SseError::TruncatedEvent));
    }
}
