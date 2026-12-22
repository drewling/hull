use super::*;

#[test]
fn provider_errors_map_to_retry_classes_without_exposing_raw_details() {
    assert_eq!(
        ProviderError::MissingOAuthProfile.failure_kind(),
        FailureKind::Authentication
    );
    assert_eq!(
        ProviderError::Authentication.to_string(),
        "Hull could not verify your provider sign-in. Check your credentials in Settings, then try again."
    );
    assert_eq!(
        ProviderError::Authentication.failure_kind(),
        FailureKind::Authentication
    );
    assert_eq!(
        ProviderError::RateLimited {
            retry_after: Some(Duration::MAX)
        }
        .failure_kind(),
        FailureKind::RateLimited
    );
    assert_eq!(
        ProviderError::Transient.failure_kind(),
        FailureKind::Transient
    );
    assert_eq!(
        ProviderError::StreamEnded {
            after_activity: false,
        }
        .failure_kind(),
        FailureKind::Transient
    );
    assert_eq!(
        ProviderError::MalformedResponse.failure_kind(),
        FailureKind::Other
    );
    assert_eq!(
        ProviderError::UnfinishedToolCall.failure_kind(),
        FailureKind::Other
    );
    assert_eq!(
        ProviderError::InvalidRequest.failure_kind(),
        FailureKind::InvalidRequest
    );
    assert_eq!(
        ProviderError::ContextWindowExceeded.failure_kind(),
        FailureKind::ContextWindowExceeded
    );
    assert_eq!(
        ProviderError::ContextWindowExceeded.to_string(),
        "This request is too long for the selected model. Shorten it or choose a model that accepts longer requests."
    );
    assert_eq!(
        ProviderError::UnsupportedCapability.failure_kind(),
        FailureKind::UnsupportedCapability
    );
    assert_eq!(
        ProviderError::Cancelled.failure_kind(),
        FailureKind::Cancelled
    );
    assert_eq!(
        ProviderError::MaxTokens {
            max_output_tokens: 256,
        }
        .failure_kind(),
        FailureKind::Other
    );
    assert_eq!(
        ProviderError::MaxTokens {
            max_output_tokens: 0
        }
        .to_string(),
        "The response reached its output limit. Increase the output limit or ask for a shorter response."
    );
    assert_eq!(ProviderError::Protocol.failure_kind(), FailureKind::Other);
    assert_eq!(
        ProviderError::MaxTokens {
            max_output_tokens: 256,
        }
        .to_string(),
        "The response reached its 256-token limit. Increase the output limit or ask for a shorter response."
    );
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
        "The provider returned an unexpected response. Review the transcript, then send a message in this conversation to continue the same work."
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
