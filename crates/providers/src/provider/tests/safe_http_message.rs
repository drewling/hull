use super::super::SafeProviderHttpErrorMessage;
use super::super::safe_message::MAX_PROVIDER_HTTP_ERROR_MESSAGE_CHARS;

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
