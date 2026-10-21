//! Provider adapters and provider-owned routing policy.

mod fallback;
mod sse;

pub use fallback::{
    Attempt, CredentialRef, FailureKind, FallbackPolicy, ProviderId, Route, RouteId,
};
pub use sse::{SseDecoder, SseError};

#[cfg(test)]
mod tests {
    use super::{Attempt, CredentialRef, FailureKind, FallbackPolicy, ProviderId, Route, RouteId};

    fn route(id: &str, provider: &str, credential: Option<&str>) -> Route {
        Route {
            id: RouteId::from(id),
            provider: ProviderId::from(provider),
            credential: credential.map(CredentialRef::from),
        }
    }

    #[test]
    fn authentication_failure_skips_sibling_models_using_the_same_credential() {
        let routes = [
            route("openai-primary", "openai", Some("credential-a")),
            route("openai-sibling", "openai", Some("credential-a")),
            route("anthropic-alt", "anthropic", Some("credential-b")),
        ];
        let attempts = [Attempt {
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
                route: RouteId::from("openai-primary"),
                failure: FailureKind::Transient,
            },
            Attempt {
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
            route: RouteId::from("openai-primary"),
            failure: FailureKind::InvalidRequest,
        }];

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
                route: RouteId::from("openai-primary"),
                failure: FailureKind::Authentication,
            },
            Attempt {
                route: RouteId::from("anthropic-primary"),
                failure: FailureKind::Transient,
            },
        ];

        let next = FallbackPolicy::next_route(&routes, &attempts);

        assert_eq!(next.map(|route| route.id.as_str()), Some("gemini-alt"));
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
