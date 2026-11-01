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

    #[test]
    fn provider_trait_is_object_safe() {
        fn accepts_dyn_provider(_: &dyn super::Provider) {}

        let _ = accepts_dyn_provider;
    }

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
    fn invalid_request_does_not_trigger_automatic_fallback() {
        let routes = [
            route("openai-primary", "openai", Some("credential-a")),
            route("anthropic-alt", "anthropic", Some("credential-b")),
        ];
        let attempts = [Attempt {
            id: AttemptId::new(),
            route: RouteId::from("openai-primary"),
            failure: FailureKind::InvalidRequest,
        }];

        assert!(FallbackPolicy::next_route(&routes, &attempts).is_none());
    }

    #[test]
    fn context_window_exceeded_does_not_trigger_automatic_fallback() {
        let routes = [
            route("openai-primary", "openai", Some("credential-a")),
            route("anthropic-alt", "anthropic", Some("credential-b")),
        ];
        let attempts = [Attempt {
            id: AttemptId::new(),
            route: RouteId::from("openai-primary"),
            failure: FailureKind::ContextWindowExceeded,
        }];

        assert!(FallbackPolicy::next_route(&routes, &attempts).is_none());
    }

    #[test]
    fn rate_limited_failure_allows_only_an_unattempted_approved_route() {
        let routes = [
            route("openai-primary", "openai", Some("credential-a")),
            route("anthropic-alt", "anthropic", Some("credential-b")),
        ];
        let attempts = [Attempt {
            id: AttemptId::new(),
            route: RouteId::from("openai-primary"),
            failure: FailureKind::RateLimited,
        }];

        assert_eq!(
            FallbackPolicy::next_route(&routes, &attempts).map(|route| route.id.as_str()),
            Some("anthropic-alt")
        );
    }

    #[test]
    fn unsupported_capability_allows_an_unattempted_approved_route() {
        let routes = [
            route("openai-primary", "openai", Some("credential-a")),
            route("anthropic-alt", "anthropic", Some("credential-b")),
        ];
        let attempts = [Attempt {
            id: AttemptId::new(),
            route: RouteId::from("openai-primary"),
            failure: FailureKind::UnsupportedCapability,
        }];

        assert_eq!(
            FallbackPolicy::next_route(&routes, &attempts).map(|route| route.id.as_str()),
            Some("anthropic-alt")
        );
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

    #[test]
    fn fallback_uses_configured_routes_and_skips_unsupported_capabilities() {
        let routes = [
            route("primary", "alpha", Some("credential-a")),
            Route::new(
                RouteId::from("no-disclosure-approval"),
                ProviderId::from("beta"),
                "https://beta.example/v1",
                "model-b",
                Some(CredentialRef::from("credential-b")),
                RouteCapabilities {
                    required: [Capability::Streaming].into_iter().collect(),
                    available: [Capability::Streaming].into_iter().collect(),
                },
            ),
            Route::new(
                RouteId::from("missing-capability"),
                ProviderId::from("gamma"),
                "https://gamma.example/v1",
                "model-c",
                Some(CredentialRef::from("credential-c")),
                RouteCapabilities {
                    required: [Capability::Streaming].into_iter().collect(),
                    available: std::collections::BTreeSet::new().into_iter().collect(),
                },
            ),
            route("safe", "delta", Some("credential-d")),
        ];
        let attempts = [Attempt {
            id: AttemptId::new(),
            route: RouteId::from("primary"),
            failure: FailureKind::Transient,
        }];

        let next = FallbackPolicy::next_route(&routes, &attempts);
        assert_eq!(
            next.map(|route| route.id.as_str()),
            Some("no-disclosure-approval")
        );
    }

    #[test]
    fn fallback_rejects_route_that_requires_unavailable_capability() {
        let routes = [
            route("primary", "alpha", Some("credential-a")),
            Route::new(
                RouteId::from("inconsistent"),
                ProviderId::from("beta"),
                "https://beta.example/v1",
                "model-b",
                Some(CredentialRef::from("credential-b")),
                RouteCapabilities {
                    required: [Capability::Streaming, Capability::ToolCalls]
                        .into_iter()
                        .collect(),
                    available: [Capability::Streaming].into_iter().collect(),
                },
            ),
        ];
        let attempts = [Attempt {
            id: AttemptId::new(),
            route: RouteId::from("primary"),
            failure: FailureKind::Transient,
        }];

        assert!(FallbackPolicy::next_route(&routes, &attempts).is_none());
    }

    #[test]
    fn route_keeps_endpoint_and_model_identity() {
        let candidate = Route::new(
            RouteId::from("primary"),
            ProviderId::from("alpha"),
            "https://user:secret@example.com/v1?token=private",
            "model-a",
            Some(CredentialRef::from("credential-secret")),
            RouteCapabilities {
                required: [Capability::Streaming].into_iter().collect(),
                available: [Capability::Streaming].into_iter().collect(),
            },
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
    fn retry_decision_stops_when_budget_deadline_would_be_exceeded() {
        use super::{RetryBudget, RetryDecision};
        use std::time::{Duration, UNIX_EPOCH};

        let routes = [route("primary", "alpha", Some("credential-a"))];
        let attempts = [Attempt {
            id: AttemptId::new(),
            route: RouteId::from("primary"),
            failure: FailureKind::Transient,
        }];
        let now = UNIX_EPOCH + Duration::from_secs(100);
        let budget = RetryBudget::new(3, now + Duration::from_secs(5), Duration::from_secs(60));
        assert_eq!(
            FallbackPolicy::decide(
                &routes,
                &attempts,
                &budget,
                now,
                Some(Duration::from_secs(6)),
                Duration::ZERO
            ),
            RetryDecision::Stop
        );
    }

    #[test]
    fn retry_decision_stops_for_unapproved_route() {
        use super::{RetryBudget, RetryDecision};
        use std::time::{Duration, UNIX_EPOCH};

        let attempts = [Attempt {
            id: AttemptId::new(),
            route: RouteId::from("not-approved"),
            failure: FailureKind::Transient,
        }];
        let now = UNIX_EPOCH + Duration::from_secs(100);
        let budget = RetryBudget::new(3, now + Duration::from_secs(30), Duration::from_secs(10));

        assert_eq!(
            FallbackPolicy::decide(&[], &attempts, &budget, now, None, Duration::ZERO),
            RetryDecision::Stop
        );
    }

    #[test]
    fn retry_decision_respects_attempt_and_delay_budgets() {
        use super::{RetryBudget, RetryDecision};
        use std::time::{Duration, UNIX_EPOCH};

        let routes = [route("primary", "alpha", Some("credential-a"))];
        let attempts = [Attempt {
            id: AttemptId::new(),
            route: RouteId::from("primary"),
            failure: FailureKind::RateLimited,
        }];
        let now = UNIX_EPOCH + Duration::from_secs(100);
        let budget = RetryBudget::new(2, now + Duration::from_secs(30), Duration::from_secs(10));
        assert_eq!(
            FallbackPolicy::decide(
                &routes,
                &attempts,
                &budget,
                now,
                Some(Duration::from_secs(20)),
                Duration::from_secs(2)
            ),
            RetryDecision::Stop
        );
        let exhausted = [
            attempts[0].clone(),
            Attempt {
                id: AttemptId::new(),
                route: RouteId::from("primary"),
                failure: FailureKind::RateLimited,
            },
        ];
        assert_eq!(
            FallbackPolicy::decide(&routes, &exhausted, &budget, now, None, Duration::ZERO),
            RetryDecision::Stop
        );
    }

    #[test]
    fn retry_delay_adds_jitter_to_retry_after() {
        use super::{RetryBudget, RetryDecision};
        use std::time::{Duration, UNIX_EPOCH};

        let routes = [route("primary", "alpha", Some("credential-a"))];
        let attempts = [Attempt {
            id: AttemptId::new(),
            route: RouteId::from("primary"),
            failure: FailureKind::RateLimited,
        }];
        let now = UNIX_EPOCH + Duration::from_secs(100);
        let budget = RetryBudget::new(3, now + Duration::from_secs(30), Duration::from_secs(20));

        assert_eq!(
            FallbackPolicy::decide(
                &routes,
                &attempts,
                &budget,
                now,
                Some(Duration::from_secs(7)),
                Duration::from_secs(3)
            ),
            RetryDecision::RetryAt(now + Duration::from_secs(10))
        );
    }

    #[test]
    fn retry_after_above_cap_uses_next_approved_route_instead_of_retrying_early() {
        use super::{RetryBudget, RetryDecision};
        use std::time::{Duration, UNIX_EPOCH};

        let routes = [
            route("primary", "alpha", Some("credential-a")),
            route("fallback", "beta", Some("credential-b")),
        ];
        let attempts = [Attempt {
            id: AttemptId::new(),
            route: RouteId::from("primary"),
            failure: FailureKind::RateLimited,
        }];
        let now = UNIX_EPOCH + Duration::from_secs(100);
        let budget = RetryBudget::new(3, now + Duration::from_secs(4_000), Duration::from_secs(10));

        assert_eq!(
            FallbackPolicy::decide(
                &routes,
                &attempts,
                &budget,
                now,
                Some(Duration::from_secs(3_600)),
                Duration::ZERO
            ),
            RetryDecision::NextRoute(RouteId::from("fallback"))
        );
    }

    #[test]
    fn extreme_retry_after_is_bounded_by_policy_and_never_shortened() {
        use super::{RetryBudget, RetryDecision};
        use std::time::{Duration, UNIX_EPOCH};

        let routes = [
            route("primary", "alpha", Some("credential-a")),
            route("fallback", "beta", Some("credential-b")),
        ];
        let attempts = [Attempt {
            id: AttemptId::new(),
            route: RouteId::from("primary"),
            failure: FailureKind::RateLimited,
        }];
        let now = UNIX_EPOCH + Duration::from_secs(100);
        let budget = RetryBudget::new(3, now + Duration::from_secs(30), Duration::from_secs(10));

        assert_eq!(
            FallbackPolicy::decide(
                &routes,
                &attempts,
                &budget,
                now,
                Some(Duration::MAX),
                Duration::ZERO,
            ),
            RetryDecision::NextRoute(RouteId::from("fallback"))
        );

        let no_fallback = [routes[0].clone()];
        assert_eq!(
            FallbackPolicy::decide(
                &no_fallback,
                &attempts,
                &budget,
                now,
                Some(Duration::MAX),
                Duration::ZERO,
            ),
            RetryDecision::Stop
        );
    }

    #[test]
    fn retry_budget_also_bounds_route_fallback_attempts() {
        use super::{RetryBudget, RetryDecision};
        use std::time::{Duration, UNIX_EPOCH};

        let routes = [
            route("primary", "alpha", Some("credential-a")),
            route("fallback", "beta", Some("credential-b")),
        ];
        let attempts = [Attempt {
            id: AttemptId::new(),
            route: RouteId::from("primary"),
            failure: FailureKind::Authentication,
        }];
        let now = UNIX_EPOCH + Duration::from_secs(100);
        let budget = RetryBudget::new(1, now + Duration::from_secs(30), Duration::from_secs(10));
        assert_eq!(
            FallbackPolicy::decide(&routes, &attempts, &budget, now, None, Duration::ZERO),
            RetryDecision::Stop
        );
        let expired_budget =
            RetryBudget::new(3, now - Duration::from_secs(1), Duration::from_secs(10));
        assert_eq!(
            FallbackPolicy::decide(
                &routes,
                &attempts,
                &expired_budget,
                now,
                None,
                Duration::ZERO
            ),
            RetryDecision::Stop
        );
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
