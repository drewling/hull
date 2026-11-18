//! Pre-send provider recovery only. Submitted messages remain attached to their persisted run.
//! Completion failures are not inferred here or replayed automatically.

use gpui::{Context, Window};
use hull_core::CommandId;
use hull_runtime::{
    PROVIDER_CHECK_FAILED_MESSAGE, ProviderConnectionError, ProviderConnectionOption,
    ProviderRecoveryStatus, RouteId,
};

use crate::runtime_data::RuntimeHostData;

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) enum Action {
    OpenSettings,
    Refresh,
}

impl super::SeatView {
    pub(super) fn run_recovery_action(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if super::unknown_run_blocks_send(&self.current_run) {
            if let Some(refresh) = &self.refresh_project_home {
                refresh(&gpui::ClickEvent::default(), window, cx);
            }
            return;
        }
        let Some(action) = self
            .provider_recovery
            .as_ref()
            .and_then(|recovery| recovery.actions.get(index))
            .cloned()
        else {
            return;
        };
        match action {
            Action::OpenSettings => {
                window.dispatch_action(Box::new(crate::keymap::OpenSettings), cx)
            }
            Action::Refresh => {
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
        ProviderConnectionError::Authentication(_) => "authentication",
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
    match status {
        ProviderRecoveryStatus::NoRoute => {
            let (message, action_label, actions) = if options_error.is_some() {
                (
                    PROVIDER_CHECK_FAILED_MESSAGE.to_owned(),
                    "Refresh settings".to_owned(),
                    vec![Action::Refresh],
                )
            } else {
                (
                    "Connect a provider to start work.".to_owned(),
                    "Connect".to_owned(),
                    vec![Action::OpenSettings],
                )
            };
            Some(Feedback {
                message,
                action_label,
                actions,
                blocks_send: true,
            })
        }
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
                    if *reason == PROVIDER_CHECK_FAILED_MESSAGE {
                        PROVIDER_CHECK_FAILED_MESSAGE.to_owned()
                    } else {
                        format!("{reason} {error}")
                    },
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
                    vec![Action::OpenSettings],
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
            actions: vec![Action::OpenSettings],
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
