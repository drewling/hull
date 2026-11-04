use hull_providers::{ProviderError, ProviderErrorClass};

pub(super) fn provider_error_class(error: &ProviderError) -> &'static str {
    match error {
        ProviderError::Authentication => "authentication",
        ProviderError::CredentialStateUnavailable | ProviderError::KeychainAccessDenied => {
            "credential_state_unavailable"
        }
        ProviderError::RateLimited { .. } => "rate_limited",
        ProviderError::Transient => "transient",
        ProviderError::InvalidRequest => "invalid_request",
        ProviderError::UnsupportedCapability => "unsupported_capability",
        ProviderError::Cancelled => "cancelled",
        ProviderError::MaxTokens { .. } => "max_tokens",
        ProviderError::Protocol | ProviderError::ProtocolDiagnostic { .. } => "protocol",
        ProviderError::HttpResponse { .. } => "http_response",
        ProviderError::Caused { class, .. } => caused_class_label(*class),
        _ => "other",
    }
}

const fn caused_class_label(class: ProviderErrorClass) -> &'static str {
    match class {
        ProviderErrorClass::Authentication => "authentication",
        ProviderErrorClass::CredentialStateUnavailable
        | ProviderErrorClass::KeychainAccessDenied => "credential_state_unavailable",
        ProviderErrorClass::InvalidRequest => "invalid_request",
        ProviderErrorClass::Protocol => "protocol",
        ProviderErrorClass::Transient => "transient",
    }
}

#[cfg(test)]
mod tests {
    use super::provider_error_class;
    use hull_providers::{ProviderError, ProviderErrorClass};

    #[test]
    fn source_backed_errors_keep_static_classes_without_formatting_sources() {
        let cases = [
            (ProviderErrorClass::Transient, "transient"),
            (ProviderErrorClass::Protocol, "protocol"),
            (
                ProviderErrorClass::CredentialStateUnavailable,
                "credential_state_unavailable",
            ),
            (
                ProviderErrorClass::KeychainAccessDenied,
                "credential_state_unavailable",
            ),
            (ProviderErrorClass::Authentication, "authentication"),
            (ProviderErrorClass::InvalidRequest, "invalid_request"),
        ];

        for (class, expected) in cases {
            let error = ProviderError::with_source(
                class,
                std::io::Error::other("private transport diagnostic"),
            );

            assert_eq!(provider_error_class(&error), expected);
        }
    }
}
