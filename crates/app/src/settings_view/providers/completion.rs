//! Mapping of a finished provider action to the feedback and follow-up the row shows.

use super::{
    ActionCompletion, ProfileAction, ProfileFeedback, ProviderProfiles, provider_action_context,
};
use crate::settings_view::{SettingsPage, SettingsView};
use crate::toast_stack::ToastWindowExt as _;
use gpui::{Context, Window};
use hull_runtime::{ProviderConnectionError, auth::AuthError};
use std::rc::Rc;

const CALLBACK_PORT_IN_USE: &str =
    "Port 1455 is in use. Quit the other ChatGPT or Codex sign-in, then try again.";

const SIGN_IN_DENIED: &str = "Sign-in was denied on the provider page. Try again to approve it.";
const SIGN_IN_STATE_MISMATCH: &str =
    "That code belongs to a different sign-in. Try again and use the new code.";
const SIGN_IN_CODE_INVALID: &str =
    "That isn’t a sign-in code. Paste the code or the full address from the browser.";
const SIGN_IN_EXCHANGE_REFUSED: &str =
    "The provider refused the sign-in code. It may have expired. Try again.";

pub(super) fn sign_in_error_completion(error: &ProviderConnectionError) -> ActionCompletion {
    let message = match error {
        ProviderConnectionError::Authentication(AuthError::UnsupportedPlatform) => {
            "Provider credentials and sign-in are unavailable in this Windows prototype."
        }
        ProviderConnectionError::Authentication(AuthError::SignInDenied) => SIGN_IN_DENIED,
        ProviderConnectionError::Authentication(AuthError::SignInStateMismatch) => {
            SIGN_IN_STATE_MISMATCH
        }
        ProviderConnectionError::Authentication(AuthError::SignInCodeInvalid) => {
            SIGN_IN_CODE_INVALID
        }
        ProviderConnectionError::Authentication(AuthError::SignInExchangeRefused) => {
            SIGN_IN_EXCHANGE_REFUSED
        }
        ProviderConnectionError::Authentication(
            AuthError::Browser | AuthError::BrowserWorker(_),
        ) => "Couldn’t open the browser.",
        ProviderConnectionError::Authentication(AuthError::Provider) => {
            "Provider sign-in failed. Check your account."
        }
        ProviderConnectionError::Authentication(AuthError::CallbackPortInUse) => {
            CALLBACK_PORT_IN_USE
        }
        ProviderConnectionError::CatalogCache => {
            "Signed in, but Hull couldn’t clear the old model list."
        }
        ProviderConnectionError::Authentication(
            AuthError::InvalidMetadata
            | AuthError::InvalidMetadataJson(_)
            | AuthError::SerializeMetadata(_),
        ) => "Provider connection metadata is invalid.",
        ProviderConnectionError::Authentication(
            AuthError::MetadataIo | AuthError::MetadataIoCause(_) | AuthError::MetadataWorker(_),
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
        ProviderConnectionError::RuntimeUnavailable => "Hull is unavailable. Reopen the project.",
        ProviderConnectionError::Authentication(_) => "Couldn’t connect provider. Check settings.",
    };
    ActionCompletion {
        feedback: Some(ProfileFeedback {
            message,
            is_error: true,
            retry_sign_in: !matches!(
                error,
                ProviderConnectionError::Authentication(
                    AuthError::Provider | AuthError::UnsupportedPlatform
                )
            ),
        }),
        return_to_context: false,
        observe_status: true,
        credentials_changed: false,
    }
}

pub(super) fn reconnect_completion() -> ActionCompletion {
    ActionCompletion {
        feedback: Some(ProfileFeedback {
            message: "Signed in.",
            is_error: false,
            retry_sign_in: false,
        }),
        return_to_context: true,
        observe_status: true,
        credentials_changed: true,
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
    if feedback.retry_sign_in {
        let accessible = format!(
            "Retry connecting {}",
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
                    view.update(cx, |view, cx| retry_connection(view, &route, &identity, cx))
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
    cx: &mut Context<SettingsView>,
) {
    if !view.visible || view.page != SettingsPage::Providers {
        return;
    }
    let Some(index) = view.provider_profiles.rows.iter().position(|row| {
        &row.option.route_id == route && Rc::ptr_eq(&row.feedback_id, identity) && !row.busy
    }) else {
        return;
    };
    let focus = view.provider_profiles.rows[index].action_focus.clone();
    let context = provider_action_context(view, focus, view.focus.clone());
    view.provider_profiles
        .start_action(index, ProfileAction::SignIn, context, cx);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unsupported_sign_in_has_explicit_feedback_without_a_retry() {
        let outcome = sign_in_error_completion(&ProviderConnectionError::Authentication(
            AuthError::UnsupportedPlatform,
        ));
        let feedback = outcome.feedback.unwrap();
        assert_eq!(
            feedback.message,
            "Provider credentials and sign-in are unavailable in this Windows prototype."
        );
        assert!(feedback.is_error);
        assert!(!feedback.retry_sign_in);
        assert!(!outcome.return_to_context && !outcome.credentials_changed);
    }

    #[test]
    fn only_a_completed_reconnect_releases_picker_credential_denials() {
        assert!(reconnect_completion().credentials_changed);
        assert!(
            !sign_in_error_completion(&ProviderConnectionError::Authentication(
                AuthError::Provider
            ))
            .credentials_changed
        );
    }

    #[test]
    fn denied_mismatched_invalid_and_refused_sign_ins_each_have_their_own_message() {
        let cases = [
            (AuthError::SignInDenied, SIGN_IN_DENIED),
            (AuthError::SignInStateMismatch, SIGN_IN_STATE_MISMATCH),
            (AuthError::SignInCodeInvalid, SIGN_IN_CODE_INVALID),
            (AuthError::SignInExchangeRefused, SIGN_IN_EXCHANGE_REFUSED),
        ];
        let mut seen = std::collections::HashSet::new();
        for (error, expected) in cases {
            let feedback =
                sign_in_error_completion(&ProviderConnectionError::Authentication(error))
                    .feedback
                    .unwrap();
            assert_eq!(feedback.message, expected);
            assert!(feedback.is_error && feedback.retry_sign_in);
            assert!(seen.insert(feedback.message));
        }
    }
    #[test]
    fn busy_callback_port_has_its_own_message_and_offers_a_retry() {
        let error = ProviderConnectionError::Authentication(AuthError::CallbackPortInUse);
        let feedback = sign_in_error_completion(&error).feedback.unwrap();
        assert_eq!(feedback.message, CALLBACK_PORT_IN_USE);
        assert!(feedback.is_error && feedback.retry_sign_in);
    }
}
