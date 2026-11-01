#![cfg_attr(test, allow(dead_code, unused_imports))]
//! Provider adapters and provider-owned routing policy.

mod fallback;
mod input_estimate;
mod model_capabilities;
mod pricing;
mod provider;
mod rate_limit;
mod sse;

pub mod adapters;

pub use fallback::{
    Attempt, Capability, CapabilityAvailability, CapabilityRequirements, CredentialRef,
    FailureKind, FallbackPolicy, ProviderId, RetryBudget, RetryDecision, Route, RouteCapabilities,
    RouteId, parse_retry_after,
};
pub use input_estimate::{InputRequestCoverage, InputTokenProvenance, ProviderInputEstimate};
pub use model_capabilities::{ModelCapabilities, model_capabilities};
pub use pricing::{PRICE_CATALOG_REVISION, calculate_usage_cost};
pub use provider::{
    Provider, ProviderEffort, ProviderError, ProviderErrorClass, ProviderEvent, ProviderFuture,
    ProviderProtocolDiagnostic, ProviderRateLimitWindow, ProviderRequest, ProviderStream,
    RateLimitWindowKind,
};
pub use sse::{SseDecoder, SseError};

#[cfg(test)]
mod tests {
    use super::{
        Attempt, Capability, CredentialRef, FailureKind, FallbackPolicy, ProviderId, Route,
        RouteCapabilities, RouteId,
    };
    use hull_core::AttemptId;



    fn route(id: &str, provider: &str, credential: Option<&str>) -> Route {
        Route::new(
            RouteId::from(id),
            ProviderId::from(provider),
            format!("https://{provider}.example/v1"),
            "model-a",
            credential.map(CredentialRef::from),
            RouteCapabilities {
                required: [Capability::Streaming].into_iter().collect(),
                available: [Capability::Streaming].into_iter().collect(),
            },
        )
    }

    #[test]
    fn authentication_failure_skips_sibling_models_using_the_same_credential() {
        let routes = [
            route("openai-primary", "openai", Some("credential-a")),
            route("openai-sibling", "openai", Some("credential-a")),
            route("anthropic-alt", "anthropic", Some("credential-b")),
        ];
        let attempts = [Attempt {
            id: AttemptId::new(),
            route: RouteId::from("openai-primary"),
            failure: FailureKind::Authentication,
        }];

        let next = FallbackPolicy::next_route(&routes, &attempts);

        assert_eq!(next.map(|route| route.id.as_str()), Some("anthropic-alt"));
    }

    #[test]
    fn fallback_never_repeats_a_route_or_invents_one_outside_approved_list() {
        let routes = [
            route("openai-primary", "openai", Some("credential-a")),
            route("anthropic-alt", "anthropic", Some("credential-b")),
        ];
        let attempts = [
            Attempt {
                id: AttemptId::new(),
                route: RouteId::from("openai-primary"),
                failure: FailureKind::Transient,
            },
            Attempt {
                id: AttemptId::new(),
                route: RouteId::from("anthropic-alt"),
                failure: FailureKind::Transient,
            },
        ];

        assert!(FallbackPolicy::next_route(&routes, &attempts).is_none());
    }









    #[test]
    fn unknown_auth_credential_quarantines_only_the_failed_provider() {
        let routes = [
            route("openai-primary", "openai", None),
            route("openai-sibling", "openai", Some("credential-a")),
            route("anthropic-alt", "anthropic", Some("credential-b")),
        ];
        let attempts = [Attempt {
            id: AttemptId::new(),
            route: RouteId::from("openai-primary"),
            failure: FailureKind::Authentication,
        }];

        let next = FallbackPolicy::next_route(&routes, &attempts);

        assert_eq!(next.map(|route| route.id.as_str()), Some("anthropic-alt"));
    }

    #[test]
    fn authentication_quarantine_persists_across_later_route_failures() {
        let routes = [
            route("openai-primary", "openai", Some("credential-a")),
            route("openai-sibling", "openai", Some("credential-a")),
            route("anthropic-primary", "anthropic", Some("credential-b")),
            route("gemini-alt", "gemini", Some("credential-c")),
        ];
        let attempts = [
            Attempt {
                id: AttemptId::new(),
                route: RouteId::from("openai-primary"),
                failure: FailureKind::Authentication,
            },
            Attempt {
                id: AttemptId::new(),
                route: RouteId::from("anthropic-primary"),
                failure: FailureKind::Transient,
            },
        ];

        let next = FallbackPolicy::next_route(&routes, &attempts);

        assert_eq!(next.map(|route| route.id.as_str()), Some("gemini-alt"));
    }




































}
