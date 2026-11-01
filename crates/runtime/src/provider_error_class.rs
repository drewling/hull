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
        ProviderError::MaxTokens => "max_tokens",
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
    
    


}
