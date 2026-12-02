//! Mapping of a finished provider action to the feedback and follow-up the row shows.

use super::{
    ActionCompletion, ProfileAction, ProfileFeedback, ProviderProfiles, provider_action_context,
};
use crate::settings_view::{SettingsPage, SettingsView};
use crate::toast_stack::ToastWindowExt as _;
use gpui::{Context, Window};
use hull_runtime::{ProviderConnectionError, ProviderReconnectOutcome, auth::AuthError};
use std::rc::Rc;

fn reconnect_message(outcome: &ProviderReconnectOutcome) -> &'static str {
    match outcome {
        ProviderReconnectOutcome::SignInCompleted { .. } => "Signed in.",
        ProviderReconnectOutcome::SignInCompletedButRefreshFailed { .. } => {
            "Hull couldn't update provider settings."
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
        let message = match error {
            ProviderConnectionError::Authentication(
                AuthError::Browser | AuthError::BrowserWorker(_),
            ) => "Hull couldn't open the system browser. Try again.",
            ProviderConnectionError::Authentication(AuthError::NoClaudeCodeLogin) => {
                hull_runtime::auth::NO_CLAUDE_CODE_LOGIN_MESSAGE
            }
            ProviderConnectionError::Authentication(AuthError::NoDefaultKeychain) => {
                "No default Keychain is available. Set a default Keychain in Keychain Access, then try again."
            }
            ProviderConnectionError::Authentication(AuthError::Provider) => {
                "Provider connection couldn’t be completed. Check your provider account."
            }
            ProviderConnectionError::MetadataSave { .. } => {
                "Hull couldn't update provider connection details."
            }
            ProviderConnectionError::Authentication(
                AuthError::InvalidMetadata
                | AuthError::InvalidMetadataJson(_)
                | AuthError::SerializeMetadata(_),
            ) => "Provider connection metadata is invalid. Review provider settings and try again.",
            ProviderConnectionError::Authentication(
                AuthError::MetadataIo
                | AuthError::MetadataIoCause(_)
                | AuthError::MetadataWorker(_),
            ) => "Hull couldn't update provider connection details. Try again.",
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
        let retry_metadata = match error {
            ProviderConnectionError::MetadataSave {
                provider,
                credential,
                initial_default,
                ..
            } => Some((*provider, credential.clone(), initial_default.clone())),
            _ => None,
        };
        ActionCompletion {
            feedback: Some(ProfileFeedback {
                message,
                is_error: true,
                retry_sign_in: retry_metadata.is_none()
                    && !matches!(
                        error,
                        ProviderConnectionError::Authentication(AuthError::Provider)
                    ),
                retry_route_refresh: retry_metadata.is_some(),
                retry_default: None,
                retry_metadata,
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
    let retry_default = match outcome {
        ProviderReconnectOutcome::SignInCompletedButRefreshFailed {
            initial_default, ..
        } => initial_default.clone(),
        ProviderReconnectOutcome::SignInCompleted { .. } => None,
    };
    ActionCompletion {
        feedback: Some(ProfileFeedback {
            message: reconnect_message(outcome),
            is_error: refresh_failed,
            retry_sign_in: false,
            retry_route_refresh: refresh_failed,
            retry_default,
            retry_metadata: None,
        }),
        return_to_context: matches!(outcome, ProviderReconnectOutcome::SignInCompleted { .. }),
        observe_status: true,
    }
}

pub(in crate::settings_view) fn schedule_toasts(cx: &mut Context<SettingsView>) {
    let view = cx.weak_entity();
    cx.defer(move |cx| {
        if let Some(view) = view.upgrade() {
            let handle = view.read(cx).window_handle;
            // The Settings window can close before the deferred update.
            handle
                .update(cx, |_, window, cx| {
                    view.update(cx, |view, cx| {
                        let active = view.visible && view.page == SettingsPage::Providers;
                        view.provider_profiles.sync_toasts(active, window, cx);
                        view.provider_profiles
                            .sync_discovery_toast(active, window, cx);
                    });
                })
                .ok();
        }
    });
}

impl ProviderProfiles {
    fn sync_toasts(&mut self, active: bool, window: &mut Window, cx: &mut Context<SettingsView>) {
        for key in self.feedback_toasts.drain() {
            window.remove_toast1::<SettingsView>(key, cx);
        }
        if !active {
            return;
        }
        for row in &mut self.rows {
            let Some(feedback) = row
                .feedback
                .clone()
                .filter(|_| !row.feedback_dismissed && !row.busy)
            else {
                continue;
            };
            let key = format!(
                "provider-connection-{}-{:?}",
                row.option.route_id.as_str(),
                cx.entity_id()
            );
            let toast = if feedback.is_error {
                connection_toast(row, &feedback, key.clone(), cx)
            } else {
                row.feedback = None;
                crate::toast_stack::Notice::default()
                    .id1::<SettingsView>(key.clone())
                    .message(feedback.message)
            };
            window.push_toast(toast, cx);
            self.feedback_toasts.insert(key);
        }
    }
}

fn connection_toast(
    row: &super::ProviderProfileRow,
    feedback: &ProfileFeedback,
    key: String,
    cx: &mut Context<SettingsView>,
) -> crate::toast_stack::Notice {
    let mut toast = crate::toast_stack::Notice::error()
        .id1::<SettingsView>(key)
        .message(feedback.message);
    let (route, identity, view) = (
        row.option.route_id.clone(),
        row.feedback_id.clone(),
        cx.weak_entity(),
    );
    let (dismissed_route, dismissed_id, dismissed_view) =
        (route.clone(), identity.clone(), view.clone());
    toast = toast
        .persistent()
        .with_dismiss("provider-connection-dismiss")
        .on_dismiss(move |_, cx| {
            dismissed_view
                .update(cx, |view, cx| {
                    if !view.visible || view.page != SettingsPage::Providers {
                        return;
                    }
                    if let Some(row) = view.provider_profiles.rows.iter_mut().find(|row| {
                        row.option.route_id == dismissed_route
                            && Rc::ptr_eq(&row.feedback_id, &dismissed_id)
                    }) {
                        row.feedback_dismissed = true;
                        cx.notify();
                    }
                })
                .ok();
        });
    if feedback.retry_sign_in || feedback.retry_route_refresh {
        let action = if feedback.retry_route_refresh {
            ProfileAction::RetryRoutes
        } else {
            row.retry_sign_in_action
        };
        let verb = match (
            feedback.retry_metadata.is_some(),
            feedback.retry_route_refresh,
        ) {
            (true, _) => "saving",
            (_, true) => "updating",
            _ => "connecting",
        };
        let accessible = format!(
            "Retry {verb} {}",
            super::rows::provider_label(row.option.provider)
        );
        toast = toast.action(move |_, _| {
            let accessible = accessible.clone();
            let route = route.clone();
            let identity = identity.clone();
            let view = view.clone();
            crate::theme::toast_retry("provider-connection-retry")
                .accessibility_label(accessible)
                .on_click(move |_, _, cx| {
                    view.update(cx, |view, cx| {
                        retry_connection(view, &route, &identity, (action, false), cx)
                    })
                    .ok();
                })
        });
    }
    toast
}

pub(super) fn retry_connection(
    view: &mut SettingsView,
    route: &hull_runtime::RouteId,
    identity: &Rc<()>,
    (action, dismissed): (ProfileAction, bool),
    cx: &mut Context<SettingsView>,
) {
    if !view.visible || view.page != SettingsPage::Providers {
        return;
    }
    let Some(index) = view.provider_profiles.rows.iter().position(|row| {
        &row.option.route_id == route
            && Rc::ptr_eq(&row.feedback_id, identity)
            && row.feedback_dismissed == dismissed
            && !row.busy
    }) else {
        return;
    };
    let row = &view.provider_profiles.rows[index];
    let focus = if dismissed && matches!(action, ProfileAction::RetryRoutes) {
        row.route_retry_focus.clone()
    } else {
        row.action_focus.clone()
    };
    let context = provider_action_context(view, focus, view.focus.clone());
    view.provider_profiles
        .start_action(index, action, context, cx);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_default_keychain_explains_the_local_problem_and_offers_retry() {
        let error = ProviderConnectionError::Authentication(AuthError::NoDefaultKeychain);
        let completion = sign_in_error_completion(&error);
        let feedback = completion.feedback.expect("sign-in failure shows feedback");
        assert_eq!(
            feedback.message,
            "No default Keychain is available. Set a default Keychain in Keychain Access, then try again."
        );
        assert!(feedback.is_error);
        assert!(feedback.retry_sign_in);
    }

    #[test]
    fn generic_provider_authentication_failure_does_not_offer_a_retry() {
        let error = ProviderConnectionError::Authentication(AuthError::Provider);
        let feedback = sign_in_error_completion(&error).feedback.unwrap();
        assert!(!feedback.retry_sign_in);
        assert!(!feedback.retry_route_refresh);
    }

    #[test]
    fn cancelled_sign_in_has_no_failure_feedback() {
        let error = ProviderConnectionError::Authentication(AuthError::SignInCancelled);
        assert!(sign_in_error_completion(&error).feedback.is_none());
    }

    #[test]
    fn sign_in_metadata_failure_offers_save_retry() {
        let error = ProviderConnectionError::MetadataSave {
            provider: hull_runtime::auth::AuthProvider::OpenAi,
            credential: hull_runtime::CredentialRef::from("synthetic-reference"),
            initial_default: None,
            source: Box::new(AuthError::MetadataIo),
        };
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
        assert!(feedback.retry_route_refresh);
        assert!(feedback.retry_metadata.is_some());
        assert!(!completion.return_to_context);
        assert!(completion.observe_status);
    }
}
