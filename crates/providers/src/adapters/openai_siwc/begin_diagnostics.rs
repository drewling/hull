use super::super::oauth_common::OAuthError;

#[derive(Clone, Copy)]
pub(super) enum BeginFailureStep {
    ProfileRead,
    ProfileMissing,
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
            Self::Entropy => "entropy",
            Self::LoopbackBind => "loopback_bind",
            Self::LoopbackAddress => "loopback_address",
            Self::LoopbackValidation => "loopback_validation",
        }
    }
}

pub(super) fn record_begin_failure(step: BeginFailureStep, error: OAuthError) -> OAuthError {
    tracing::warn!(
        stage = "begin",
        substep = step.as_str(),
        "provider sign-in step failed"
    );
    error
}
