//! Mapping of a finished provider action to the feedback and follow-up the row shows.

use super::{ActionCompletion, ProfileFeedback};
use hull_runtime::{ProviderConnectionError, ProviderReconnectOutcome, auth::AuthError};

fn reconnect_message(outcome: &ProviderReconnectOutcome) -> &'static str {
    match outcome {
        ProviderReconnectOutcome::SignInCompleted { .. } => {
            "Connected. Provider access is not verified until a request succeeds."
        }
        ProviderReconnectOutcome::SignInCompletedButRefreshFailed { .. } => {
            "Connected, but Hull could not refresh provider models. Refresh models."
        }
    }
}

pub(super) fn sign_in_error_completion(error: &ProviderConnectionError) -> ActionCompletion {
    if error.is_user_cancelled() {
        ActionCompletion {
            feedback: None,
            return_to_context: false,
            observe_status: false,
        }
    } else {
        let mut retry_sign_in = true;
        let message = match error {
            ProviderConnectionError::Authentication(
                AuthError::Browser | AuthError::BrowserWorker(_),
            ) => "Hull couldn't open the system browser. Try again.",
            ProviderConnectionError::Authentication(AuthError::NoClaudeCodeLogin) => {
                hull_runtime::auth::NO_CLAUDE_CODE_LOGIN_MESSAGE
            }
            ProviderConnectionError::Authentication(AuthError::Provider) => {
                "Provider connection couldn't be completed. Check your provider account and try again."
            }
            ProviderConnectionError::Authentication(
                AuthError::InvalidMetadata
                | AuthError::InvalidMetadataJson(_)
                | AuthError::SerializeMetadata(_),
            ) => {
                retry_sign_in = false;
                "Provider connection metadata is invalid. Review provider settings."
            }
            ProviderConnectionError::Authentication(
                AuthError::MetadataIo
                | AuthError::MetadataIoCause(_)
                | AuthError::MetadataWorker(_),
            ) => {
                retry_sign_in = false;
                "Hull couldn't update provider connection details."
            }
            ProviderConnectionError::Authentication(AuthError::ProfileNotConfigured)
            | ProviderConnectionError::ProfileUnavailable => {
                "The selected provider profile is no longer configured. Refresh provider settings and try again."
            }
            ProviderConnectionError::Configuration(_) => {
                "Provider settings are invalid or unavailable. Review the configuration and try again."
            }
            ProviderConnectionError::SafeUpdateUnavailable => {
                "Provider settings could not be updated safely. Refresh and try again."
            }
            ProviderConnectionError::RuntimeUnavailable => {
                "Hull is unavailable. Reopen the project and try again."
            }
            ProviderConnectionError::Authentication(_) => {
                "Provider connection could not be completed. Review the provider settings and try again."
            }
        };
        ActionCompletion {
            feedback: Some(ProfileFeedback {
                message,
                is_error: true,
                retry_sign_in,
                retry_route_refresh: false,
            }),
            return_to_context: false,
            observe_status: true,
        }
    }
}

pub(super) fn reconnect_completion(outcome: &ProviderReconnectOutcome) -> ActionCompletion {
    let refresh_failed = matches!(
        outcome,
        ProviderReconnectOutcome::SignInCompletedButRefreshFailed { .. }
    );
    ActionCompletion {
        feedback: Some(ProfileFeedback {
            message: reconnect_message(outcome),
            is_error: refresh_failed,
            retry_sign_in: false,
            retry_route_refresh: refresh_failed,
        }),
        return_to_context: matches!(outcome, ProviderReconnectOutcome::SignInCompleted { .. }),
        observe_status: true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sign_in_metadata_failure_shows_plain_error_without_sign_in_retry() {
        let error = ProviderConnectionError::Authentication(AuthError::MetadataIo);
        let completion = sign_in_error_completion(&error);
        let Some(feedback) = completion.feedback else {
            panic!("metadata binding failure should show feedback");
        };

        assert_eq!(
            feedback.message,
            "Hull couldn't update provider connection details."
        );
        assert!(feedback.is_error);
        assert!(!feedback.retry_sign_in);
        assert!(!feedback.retry_route_refresh);
        assert!(!completion.return_to_context);
        assert!(completion.observe_status);
    }
}
