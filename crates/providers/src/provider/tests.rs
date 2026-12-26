use super::*;

#[test]
fn provider_errors_map_to_retry_classes_and_safe_text() {
    use FailureKind as Kind;
    use ProviderError as Error;
    let limit = |max_output_tokens| Error::MaxTokens { max_output_tokens };
    for (error, kind) in [
        (Error::MissingOAuthProfile, Kind::Authentication),
        (Error::Authentication, Kind::Authentication),
        (
            Error::RateLimited {
                retry_after: Some(Duration::MAX),
            },
            Kind::RateLimited,
        ),
        (Error::Transient, Kind::Transient),
        (
            Error::StreamEnded {
                after_activity: false,
            },
            Kind::Transient,
        ),
        (Error::MalformedResponse, Kind::Other),
        (Error::UnfinishedToolCall, Kind::Other),
        (Error::InvalidRequest, Kind::InvalidRequest),
        (Error::ContextWindowExceeded, Kind::ContextWindowExceeded),
        (Error::UnsupportedCapability, Kind::UnsupportedCapability),
        (Error::Cancelled, Kind::Cancelled),
        (limit(256), Kind::Other),
        (Error::Protocol, Kind::Other),
    ] {
        assert_eq!(error.failure_kind(), kind, "{error:?}");
    }
    for (error, text) in [
        (
            Error::Authentication,
            "Hull could not verify your provider sign-in. Check your credentials in Settings, then try again.",
        ),
        (
            Error::ContextWindowExceeded,
            "This request is too long for the selected model. Shorten it or choose a model that accepts longer requests.",
        ),
        (
            limit(0),
            "The response reached its output limit. Increase the output limit or ask for a shorter response.",
        ),
        (
            limit(256),
            "The response reached its 256-token limit. Increase the output limit or ask for a shorter response.",
        ),
    ] {
        assert_eq!(error.to_string(), text);
    }
}

#[test]
fn caused_provider_error_preserves_source_and_safe_classification() {
    let error = ProviderError::with_source(
        FailureKind::Other,
        std::io::Error::other("secret provider response marker"),
    );

    assert_eq!(error.failure_kind(), FailureKind::Other);
    assert_eq!(
        error.to_string(),
        "The provider returned an unexpected response. Check the transcript, then send a message here to continue."
    );
    assert!(!format!("{error:?}").contains("secret provider response marker"));

    let source = StdError::source(&error).expect("the typed error source is retained");
    assert!(
        !source
            .to_string()
            .contains("secret provider response marker")
    );
    assert!(
        source
            .source()
            .expect("the original provider cause is chained")
            .to_string()
            .contains("secret provider response marker")
    );
}

#[test]
fn only_failures_that_carrying_on_can_get_past_offer_to_continue() {
    let continues =
        |error: ProviderError| ProviderError::reason_continues(&error.response_reason());
    let http = |status, source| ProviderError::HttpResponse {
        status,
        message: None,
        source: Box::new(source),
    };
    let reported = |source| ProviderError::Reported {
        message: "insufficient credit".to_owned(),
        source: Box::new(source),
    };
    let wait = Some(Duration::from_secs(5));
    for error in [
        ProviderError::connection_dropped(std::fmt::Error),
        ProviderError::TimedOut { source: None },
        ProviderError::RateLimited { retry_after: wait },
        ProviderError::ServiceUnavailable {
            retry_after: Duration::from_secs(5),
        },
        ProviderError::MalformedResponse,
        ProviderError::Protocol,
        http(500, ProviderError::Transient),
        http(429, ProviderError::RateLimited { retry_after: wait }),
        reported(ProviderError::Transient),
    ] {
        assert!(continues(error.clone()), "{error:?}");
    }
    for error in [
        ProviderError::Authentication,
        ProviderError::InvalidRequest,
        ProviderError::ContextWindowExceeded,
        http(401, ProviderError::Authentication),
        http(402, ProviderError::Protocol),
        ProviderError::oauth_refresh_error(400, None),
        reported(ProviderError::Protocol),
    ] {
        assert!(!continues(error.clone()), "{error:?}");
    }
}
