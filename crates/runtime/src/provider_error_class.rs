use hull_providers::{FailureKind, ProviderError};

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
        ProviderError::Protocol => "protocol",
        ProviderError::HttpResponse { .. } => "http_response",
        ProviderError::Caused { kind, .. } => match kind {
            FailureKind::Authentication => "authentication",
            FailureKind::InvalidRequest => "invalid_request",
            FailureKind::Transient => "transient",
            _ => "protocol",
        },
        _ => "other",
    }
}

#[cfg(test)]
mod tests {
    use super::provider_error_class;
    use hull_providers::{FailureKind, ProviderError};

    #[test]
    fn source_backed_errors_keep_static_classes_without_formatting_sources() {
        let cases = [
            (FailureKind::Transient, "transient"),
            (FailureKind::Other, "protocol"),
            (FailureKind::Authentication, "authentication"),
            (FailureKind::InvalidRequest, "invalid_request"),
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
