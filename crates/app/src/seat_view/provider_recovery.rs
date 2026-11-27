//! Pre-send provider recovery only. Submitted messages remain attached to their persisted run.
//! Completion failures are not inferred here or replayed automatically.

use gpui::{Context, Window};
use hull_core::CommandId;
use hull_runtime::{
    PROVIDER_CHECK_FAILED_MESSAGE, ProviderConnectionError, ProviderConnectionOption,
    ProviderRecoveryStatus, RouteId,
};

use crate::runtime_data::RuntimeHostData;
use crate::toast_stack::{Notice, ToastWindowExt as _};

struct ProviderCheckToast;

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) enum Action {
    OpenProviders,
    Refresh,
    Recheck,
}

impl super::SeatView {
    fn show_provider_check_toast(&self, cx: &Context<Self>) -> bool {
        self.active
            && !self.provider_recovery_busy
            && self
                .provider_recovery
                .as_ref()
                .is_some_and(|feedback| feedback.actions == [Action::Recheck])
            && self.provider_recovery_blocks_send_now(cx)
    }

    pub(super) fn sync_provider_check_toast(&self, window: &Window, cx: &mut Context<Self>) {
        let key = ("provider-check", cx.entity_id());
        if self.show_provider_check_toast(cx) == window.has_toast1::<ProviderCheckToast>(key, cx) {
            return;
        }
        cx.defer_in(window, move |view, window, cx| {
            let visible = window.has_toast1::<ProviderCheckToast>(key, cx);
            match (view.show_provider_check_toast(cx), visible) {
                (false, true) => window.remove_toast1::<ProviderCheckToast>(key, cx),
                (true, false) => {
                    let weak = cx.weak_entity();
                    window.push_toast(
                        Notice::error()
                            .id1::<ProviderCheckToast>(key)
                            .top()
                            .message("Couldn’t check providers.")
                            .action(move |_, _| {
                                let weak = weak.clone();
                                crate::theme::toast_retry("retry-provider-check")
                                    .label("Try again")
                                    .on_click(move |_, window, cx| {
                                        window.remove_toast1::<ProviderCheckToast>(key, cx);
                                        // A retained toast can outlive its seat.
                                        drop(weak.update(cx, |view, cx| {
                                            if view.show_provider_check_toast(cx) {
                                                view.run_provider_settings_refresh(true, cx);
                                            }
                                        }));
                                    })
                            }),
                        cx,
                    );
                }
                _ => {}
            }
        });
    }

    pub(super) fn dismiss_provider_check_toast(&self, cx: &mut Context<Self>) {
        let window = self.window_handle;
        let key = ("provider-check", cx.entity_id());
        cx.defer(move |cx| {
            // The window may have closed before the seat was deactivated.
            drop(window.update(cx, |_, window, cx| {
                window.remove_toast1::<ProviderCheckToast>(key, cx);
            }));
        });
    }
    pub(super) fn run_recovery_action(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(action) = self
            .provider_recovery
            .as_ref()
            .and_then(|recovery| recovery.actions.get(index))
            .cloned()
        else {
            return;
        };
        match action {
            Action::OpenProviders => {
                window.dispatch_action(Box::new(super::OpenProviderSettings), cx)
            }
            Action::Refresh | Action::Recheck => {
                let restore_focus = self.composer.read(cx).recovery_action_focused(window);
                self.run_provider_settings_refresh(restore_focus, cx);
            }
        }
    }
}

pub(super) async fn refresh_provider_settings(data: RuntimeHostData) -> Result<(), String> {
    let request_id = CommandId::new();
    data.refresh_provider_routes()
        .await
        .map(|_| ())
        .map_err(|error| {
            report_operation_failure(request_id, "refresh", &error);
            error.to_string()
        })
}

fn report_operation_failure(
    request_id: CommandId,
    action: &'static str,
    error: &ProviderConnectionError,
) {
    tracing::warn!(
        %request_id,
        action,
        failure_class = provider_connection_error_class(error),
        "provider recovery action failed"
    );
}

fn provider_connection_error_class(error: &ProviderConnectionError) -> &'static str {
    match error {
        ProviderConnectionError::Authentication(_)
        | ProviderConnectionError::MetadataSave { .. } => "authentication",
        ProviderConnectionError::Configuration(_) => "configuration",
        ProviderConnectionError::ProfileUnavailable => "profile_unavailable",
        ProviderConnectionError::SafeUpdateUnavailable => "safe_update",
        ProviderConnectionError::RuntimeUnavailable => "runtime_unavailable",
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct Feedback {
    pub message: String,
    pub action_label: String,
    pub actions: Vec<Action>,
    pub blocks_send: bool,
}

pub(super) fn ready(data: &RuntimeHostData, picker: &crate::model_picker::ModelPicker) -> bool {
    if picker.selected_route_ready() {
        return false;
    }
    if picker.has_no_configured_model() {
        return true;
    }
    !picker.is_loading()
        && !matches!(
            data.provider_recovery_status(),
            ProviderRecoveryStatus::NoRoute
        )
}

pub(super) fn load(data: &RuntimeHostData) -> Option<Feedback> {
    let status = data.provider_recovery_status();
    let options = data.provider_connection_options();
    match options {
        Ok(options) => from_status(&status, &options, None),
        Err(error) => from_status(&status, &[], Some(&error.to_string())),
    }
}

pub(super) fn from_status(
    status: &ProviderRecoveryStatus,
    options: &[ProviderConnectionOption],
    options_error: Option<&str>,
) -> Option<Feedback> {
    if matches!(status, ProviderRecoveryStatus::Unavailable { reason } if *reason == PROVIDER_CHECK_FAILED_MESSAGE)
        || (matches!(status, ProviderRecoveryStatus::NoRoute) && options_error.is_some())
    {
        return Some(Feedback {
            message: "Couldn’t check providers.".to_owned(),
            action_label: "Try again".to_owned(),
            actions: vec![Action::Recheck],
            blocks_send: true,
        });
    }
    match status {
        ProviderRecoveryStatus::NoRoute => Some(Feedback {
            message: "Connect a provider to start work.".to_owned(),
            action_label: "Connect".to_owned(),
            actions: vec![Action::OpenProviders],
            blocks_send: true,
        }),
        ProviderRecoveryStatus::CredentialsMissing {
            route_id,
            provider_name,
            ..
        } => Some(credentials_missing_feedback(
            route_id,
            provider_name,
            options,
            options_error,
        )),
        // Only a known Hull-managed OAuth route can be classified as missing credentials. A
        // configured non-OAuth route may use credentials outside Hull's metadata, so do not block
        // work or diagnose sign-in based on this flag alone.
        ProviderRecoveryStatus::Configured { .. } => None,
        ProviderRecoveryStatus::Unavailable { reason } => {
            let (message, action_label, actions) = if let Some(error) = options_error {
                (
                    format!("{reason} {error}"),
                    "Refresh settings".to_owned(),
                    vec![Action::Refresh],
                )
            } else if options.is_empty() {
                (
                    (*reason).to_owned(),
                    "Refresh settings".to_owned(),
                    vec![Action::Refresh],
                )
            } else {
                (
                    (*reason).to_owned(),
                    "Connect".to_owned(),
                    vec![Action::OpenProviders],
                )
            };
            Some(Feedback {
                message,
                action_label,
                actions,
                blocks_send: true,
            })
        }
    }
}

fn credentials_missing_feedback(
    route_id: &RouteId,
    provider_name: &'static str,
    options: &[ProviderConnectionOption],
    options_error: Option<&str>,
) -> Feedback {
    let profile_is_available = options.iter().any(|option| &option.route_id == route_id);
    if profile_is_available {
        return Feedback {
            message: format!("Connect {provider_name} to start work."),
            action_label: "Connect".to_owned(),
            actions: vec![Action::OpenProviders],
            blocks_send: true,
        };
    }

    let message = options_error.map_or_else(
        || format!("The {provider_name} connection profile is no longer available. Refresh provider settings and try again."),
        |error| format!("Connect {provider_name} to start work. {error}"),
    );
    Feedback {
        message,
        action_label: "Refresh settings".to_owned(),
        actions: vec![Action::Refresh],
        blocks_send: true,
    }
}

pub(super) fn operation_error(message: String) -> Feedback {
    Feedback {
        message,
        action_label: "Try again".to_owned(),
        actions: vec![Action::Refresh],
        blocks_send: true,
    }
}

pub(super) fn refresh_success_feedback() -> Feedback {
    Feedback {
        message: "Provider settings refreshed.".to_owned(),
        action_label: String::new(),
        actions: Vec::new(),
        blocks_send: false,
    }
}

#[cfg(test)]
mod tests;
