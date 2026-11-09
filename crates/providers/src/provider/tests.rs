use super::*;

mod safe_http_message;

#[test]
fn protocol_diagnostics_stay_out_of_user_visible_error_text() {
    let error = ProviderError::ProtocolDiagnostic {
        diagnostic: Box::new(ProviderProtocolDiagnostic {
            http_status: Some(200),
            error_type: None,
            event_type: "message_stop",
            block_type: Some("tool_use"),
            delta_type: None,
            event_types: vec!["message_start", "message_stop"].into_boxed_slice(),
            open_tool_blocks: 1,
            stop_reason: Some("tool_use"),
            stop_seen: true,
            anthropic_tool_use_start: None,
        }),
        source: None,
    };

    assert_eq!(
        error.to_string(),
        "The provider returned an unexpected response. Try again in a moment."
    );
}

#[test]
fn provider_errors_map_to_retry_classes_without_exposing_raw_details() {
    assert_eq!(
        ProviderError::MissingOAuthProfile.failure_kind(),
        FailureKind::Authentication
    );
    assert_ne!(
        ProviderError::MissingOAuthProfile,
        ProviderError::Authentication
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
    assert_eq!(ProviderError::Protocol.failure_kind(), FailureKind::Other);
    assert_eq!(
        ProviderError::Protocol.to_string(),
        "The provider returned an unexpected response. Try again in a moment."
    );
    assert_eq!(
        ProviderError::MaxTokens {
            max_output_tokens: 256,
        }
        .to_string(),
        "The response reached its 256-token limit. Increase the output limit or ask for a shorter response."
    );
}

#[test]
fn http_errors_show_only_status_and_allowlisted_provider_type() {
    let error = ProviderError::HttpResponse {
        status: 400,
        error_type: "invalid_request_error",
        message: SafeProviderHttpErrorMessage::from_untrusted(Some(
            "messages.0.content.2.type: extra inputs are not permitted",
        )),
        source: Box::new(ProviderError::InvalidRequest),
    };

    assert_eq!(
        error.to_string(),
        "The provider returned HTTP 400 (invalid_request_error). Check your provider connection, then try again."
    );
    assert!(!error.to_string().contains("messages.0.content.2.type"));
    assert!(StdError::source(&error).is_some());
}

#[test]
fn caused_provider_error_preserves_source_and_safe_classification() {
    let error = ProviderError::with_source(
        ProviderErrorClass::Protocol,
        std::io::Error::other("secret provider response marker"),
    );

    assert_eq!(error, ProviderError::Protocol);
    assert_eq!(error.failure_kind(), FailureKind::Other);
    assert_eq!(
        error.to_string(),
        "The provider returned an unexpected response. Try again in a moment."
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
