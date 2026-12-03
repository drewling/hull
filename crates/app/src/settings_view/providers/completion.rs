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
            credentials_changed: false,
        }
    } else {
        let message = match error {
            ProviderConnectionError::Authentication(
                AuthError::Browser | AuthError::BrowserWorker(_),
            ) => "Couldn’t open the browser.",
            ProviderConnectionError::Authentication(AuthError::NoClaudeCodeLogin) => {
                "Sign in with the claude command first."
            }
            ProviderConnectionError::Authentication(AuthError::NoDefaultKeychain) => {
                "Set a default Keychain in Keychain Access."
            }
            ProviderConnectionError::Authentication(AuthError::Provider) => {
                "Provider sign-in failed. Check your account."
            }
            ProviderConnectionError::MetadataSave { .. } => "Couldn’t save provider connection.",
            ProviderConnectionError::Authentication(
                AuthError::InvalidMetadata
                | AuthError::InvalidMetadataJson(_)
                | AuthError::SerializeMetadata(_),
            ) => "Provider connection metadata is invalid.",
            ProviderConnectionError::Authentication(
                AuthError::MetadataIo
                | AuthError::MetadataIoCause(_)
                | AuthError::MetadataWorker(_),
            ) => "Couldn’t save provider connection.",
            ProviderConnectionError::Authentication(AuthError::ProfileNotConfigured)
            | ProviderConnectionError::ProfileUnavailable => {
                "Provider profile is no longer configured."
            }
            ProviderConnectionError::Configuration(_) => {
                "Provider settings are invalid or unavailable."
            }
            ProviderConnectionError::SafeUpdateUnavailable => {
                "Couldn’t safely update provider settings."
            }
            ProviderConnectionError::RuntimeUnavailable => {
                "Hull is unavailable. Reopen the project."
            }
            ProviderConnectionError::Authentication(_) => {
                "Couldn’t connect provider. Check settings."
            }
        };
        let retry_metadata = match error {
            ProviderConnectionError::MetadataSave { receipt, .. } => Some(receipt.clone()),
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
                retry_saved_reconnect: None,
                retry_metadata,
            }),
            return_to_context: false,
            observe_status: true,
            credentials_changed: false,
        }
    }
}

pub(super) fn reconnect_completion(outcome: &ProviderReconnectOutcome) -> ActionCompletion {
    let refresh_failed = matches!(
        outcome,
        ProviderReconnectOutcome::SignInCompletedButRefreshFailed { .. }
    );
    let retry_saved_reconnect = match outcome {
        ProviderReconnectOutcome::SignInCompletedButRefreshFailed { receipt, .. } => {
            Some(receipt.clone())
        }
        ProviderReconnectOutcome::SignInCompleted { .. } => None,
    };
    ActionCompletion {
        feedback: Some(ProfileFeedback {
            message: reconnect_message(outcome),
            is_error: refresh_failed,
            retry_sign_in: false,
            retry_route_refresh: refresh_failed,
            retry_saved_reconnect,
            retry_metadata: None,
        }),
        return_to_context: matches!(outcome, ProviderReconnectOutcome::SignInCompleted { .. }),
        observe_status: true,
        credentials_changed: matches!(
            outcome,
            ProviderReconnectOutcome::SignInCompleted {
                reset_picker: true,
                ..
            }
        ),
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
        if let Some(failure) = self
            .load_error
            .clone()
            .filter(|_| !self.load_error_dismissed)
        {
            let key = format!("provider-profiles-load-{:?}", cx.entity_id());
            let dismiss = cx.weak_entity();
            let dismissed = failure.clone();
            let retry = cx.weak_entity();
            window.push_toast(
                crate::toast_stack::Notice::error()
                    .id1::<SettingsView>(key.clone())
                    .message("Couldn’t load provider profiles.")
                    .persistent()
                    .with_dismiss("provider-profiles-dismiss")
                    .on_dismiss(move |_, cx| {
                        dismiss
                            .update(cx, |view, cx| {
                                if view
                                    .provider_profiles
                                    .load_error
                                    .as_ref()
                                    .is_some_and(|current| Rc::ptr_eq(current, &dismissed))
                                {
                                    view.provider_profiles.load_error_dismissed = true;
                                    cx.notify();
                                }
                            })
                            .ok();
                    })
                    .action(move |_, _| {
                        let weak = retry.clone();
                        let failure = failure.clone();
                        crate::theme::toast_retry("settings-provider-profiles-retry-load").on_click(
                            move |_, _, cx| {
                                weak.update(cx, |view, cx| {
                                    if view.visible
                                        && view.page == SettingsPage::Providers
                                        && !view.provider_profiles.load_error_dismissed
                                        && view
                                            .provider_profiles
                                            .load_error
                                            .as_ref()
                                            .is_some_and(|current| Rc::ptr_eq(current, &failure))
                                    {
                                        let data = view.provider_profiles.data.clone();
                                        view.provider_profiles.set_data(data, cx);
                                    }
                                })
                                .ok();
                            },
                        )
                    }),
                cx,
            );
            self.feedback_toasts.insert(key);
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
                    .with_dismiss("provider-connection-success-dismiss")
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
    fn only_a_completed_reconnect_releases_picker_credential_denials() {
        let success = ProviderReconnectOutcome::SignInCompleted {
            route_id: hull_runtime::RouteId::from("synthetic"),
            reset_picker: true,
        };
        assert!(reconnect_completion(&success).credentials_changed);
        assert!(
            !sign_in_error_completion(&ProviderConnectionError::Authentication(
                AuthError::Provider
            ))
            .credentials_changed
        );
    }

    #[test]
    fn missing_default_keychain_explains_the_local_problem_and_offers_retry() {
        let error = ProviderConnectionError::Authentication(AuthError::NoDefaultKeychain);
        let completion = sign_in_error_completion(&error);
        let feedback = completion.feedback.expect("sign-in failure shows feedback");
        assert_eq!(
            feedback.message,
            "Set a default Keychain in Keychain Access."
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
}
