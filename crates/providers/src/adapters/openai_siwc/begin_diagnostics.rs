use super::super::oauth_common::OAuthError;

#[derive(Clone, Copy)]
pub(super) enum BeginFailureStep {
    ProfileRead,
    ProfileMissing,
    KeychainRead,
    KeychainWrite,
    Entropy,
    LoopbackBind,
    LoopbackAddress,
    LoopbackValidation,
}

impl BeginFailureStep {
    const fn as_str(self) -> &'static str {
        match self {
            Self::ProfileRead => "profile_read",
            Self::ProfileMissing => "profile_missing",
            Self::KeychainRead => "keychain_read",
            Self::KeychainWrite => "keychain_write",
            Self::Entropy => "entropy",
            Self::LoopbackBind => "loopback_bind",
            Self::LoopbackAddress => "loopback_address",
            Self::LoopbackValidation => "loopback_validation",
        }
    }
}

pub(super) fn record_begin_failure(step: BeginFailureStep, error: OAuthError) -> OAuthError {
    let error_class = if error.is_no_default_keychain() {
        "no_default_keychain"
    } else if error.is_keychain_denied() {
        "keychain_access_denied"
    } else {
        "other"
    };
    tracing::warn!(
        stage = "begin",
        substep = step.as_str(),
        error_class,
        "provider sign-in step failed"
    );
    error
}
