//! Provider adapters and shared routing types.

mod catalog;
mod provider;
mod rate_limit;
mod route;
mod route_config;
mod route_resolver;
mod sse;
#[cfg(any(test, feature = "test-support"))]
#[expect(dead_code, reason = "unit tests use only selected shared fixtures")]
mod test_support;

pub mod adapters;

pub use catalog::{
    DEFAULT_ANTHROPIC_MODEL, DEFAULT_OPENAI_MODEL, ModelInfo, PRICE_CATALOG_REVISION,
    calculate_usage_cost, model_info, model_info_for, models_for_provider,
};
pub use provider::{
    ImageLimits, ModelListCompleteness, Provider, ProviderEffort, ProviderError, ProviderEvent,
    ProviderFuture, ProviderModel, ProviderModelList, ProviderModelPricing,
    ProviderRateLimitWindow, ProviderRequest, ProviderSearchResult, ProviderSpeed, ProviderStream,
    RateLimitWindowKind,
};
pub(crate) use route::parse_retry_after;
pub use route::{CredentialRef, FailureKind, ProviderId, Route, RouteId};
pub use route_config::{
    DEFAULT_ANTHROPIC_API_ENDPOINT, DEFAULT_CONNECT_TIMEOUT_SECONDS, DEFAULT_OPENAI_API_ENDPOINT,
    DEFAULT_OPENROUTER_API_ENDPOINT, DEFAULT_STREAM_IDLE_TIMEOUT_SECONDS, ProviderKind, RouteAuth,
    RouteEntry, RouteFile, loopback_endpoint, valid_endpoint,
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
}
