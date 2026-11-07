use super::safe_message::MAX_PROVIDER_HTTP_ERROR_MESSAGE_CHARS;
use super::*;
use crate::{CapabilityAvailability, Provider, ProviderEvent, ProviderRequest, ProviderStream};
use futures_util::{StreamExt, stream};
use hull_core::ProviderCallId;

#[test]
fn provider_http_error_message_keeps_only_allowlisted_structure_and_reason() {
    let message = SafeProviderHttpErrorMessage::from_untrusted(Some(
        "messages.0.content.2.type: Extra inputs are not permitted; api_key=sk-ant-secret",
    ));

    assert_eq!(
        message.to_string(),
        ": messages.0.content.2.type: extra inputs are not permitted"
    );
    assert!(!format!("{message:?} {message}").contains("sk-ant-secret"));
    assert!(!format!("{message:?} {message}").contains("api_key"));
}

#[test]
fn provider_http_error_message_discards_unstructured_or_secret_paths() {
    for unsafe_message in [
        "unexpected prompt text without a field path",
        "messages.0.api_key: field required",
        "private-user-field: field required",
    ] {
        assert_eq!(
            SafeProviderHttpErrorMessage::from_untrusted(Some(unsafe_message)),
            SafeProviderHttpErrorMessage::default(),
            "unsafe diagnostic was retained: {unsafe_message}"
        );
    }
}

#[test]
fn provider_http_error_message_is_character_bounded() {
    let path = "messages.0.content.".repeat(30);
    let message =
        SafeProviderHttpErrorMessage::from_untrusted(Some(&format!("{path}type: field required")));

    assert!(message.to_string().chars().count() <= MAX_PROVIDER_HTTP_ERROR_MESSAGE_CHARS + 2);
}

struct ScriptedProvider;

impl Provider for ScriptedProvider {
    fn capabilities(&self, _route: &Route) -> CapabilityAvailability {
        CapabilityAvailability::default()
    }

    fn stream(
        &self,
        _request: ProviderRequest,
        _cancellation: CancellationToken,
    ) -> ProviderFuture<'_, Result<ProviderStream, ProviderError>> {
        Box::pin(async {
            let events = vec![
                Ok(ProviderEvent::TextDelta("answer".to_owned())),
                Ok(ProviderEvent::ToolCallStarted {
                    index: 0,
                    provider_call_id: ProviderCallId::new("native-call-1").unwrap(),
                    name: "lookup".to_owned(),
                }),
                Ok(ProviderEvent::ToolCallArgumentsDelta {
                    index: 0,
                    fragment: "{\"id\":".to_owned(),
                }),
                Ok(ProviderEvent::ToolCallComplete {
                    index: 0,
                    provider_call_id: ProviderCallId::new("native-call-1").unwrap(),
                    name: "lookup".to_owned(),
                    arguments: serde_json::json!({"id": 7}),
                }),
                Ok(ProviderEvent::Usage(TokenUsage {
                    input: 3,
                    output: 2,
                    cache_read: Some(0),
                    cache_write: Some(0),
                    cache_write_details: None,
                })),
                Ok(ProviderEvent::Completed),
            ];
            Ok(Box::pin(stream::iter(events)) as ProviderStream)
        })
    }
}

#[tokio::test]
async fn scripted_provider_streams_in_order_through_complete_call_and_usage() {
    let route = Route::new(
        crate::RouteId::from("scripted"),
        crate::ProviderId::from("scripted"),
        "https://example.invalid",
        "scripted-model",
        None,
        crate::RouteCapabilities::default(),
    );
    let request = ProviderRequest::new(route, Vec::new(), Vec::new(), None);
    let mut events = ScriptedProvider
        .stream(request, CancellationToken::new())
        .await
        .unwrap();

    assert!(matches!(
        events.next().await,
        Some(Ok(ProviderEvent::TextDelta(_)))
    ));
    assert!(matches!(
        events.next().await,
        Some(Ok(ProviderEvent::ToolCallStarted { .. }))
    ));
    assert!(matches!(
        events.next().await,
        Some(Ok(ProviderEvent::ToolCallArgumentsDelta { .. }))
    ));
    assert!(matches!(
        events.next().await,
        Some(Ok(ProviderEvent::ToolCallComplete { .. }))
    ));
    assert!(matches!(
        events.next().await,
        Some(Ok(ProviderEvent::Usage(_)))
    ));
    assert!(matches!(
        events.next().await,
        Some(Ok(ProviderEvent::Completed))
    ));
    assert!(events.next().await.is_none());
}

#[test]
fn provider_error_remains_small_enough_for_result_hot_paths() {
    assert!(
        std::mem::size_of::<ProviderError>() < 96,
        "ProviderError size is {} bytes",
        std::mem::size_of::<ProviderError>()
    );
}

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
    assert_eq!(
        format!("{error:?}"),
        "ProtocolDiagnostic { http_status: Some(200), error_type: None, event_type: \"message_stop\", block_type: Some(\"tool_use\"), delta_type: None, event_types: [\"message_start\", \"message_stop\"], open_tool_blocks: 1, stop_reason: Some(\"tool_use\"), stop_seen: true, anthropic_tool_use_start: None, source: None }"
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
        format!("{:?}", ProviderError::ContextWindowExceeded),
        "ContextWindowExceeded"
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
