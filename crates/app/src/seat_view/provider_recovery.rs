//! Pre-send provider recovery only. Submitted messages remain attached to their persisted run.
//! Completion failures are not inferred here or replayed automatically.

use gpui::{Context, Window};
use gpui_component::Disableable as _;
use hull_core::CommandId;
use hull_runtime::{
    PROVIDER_CHECK_FAILED_MESSAGE, ProviderConnectionError, ProviderConnectionOption,
    ProviderRecoveryStatus, RouteId,
};

use crate::runtime_data::RuntimeHostData;
use crate::toast_stack::{Notice, ToastWindowExt as _};

struct ProviderRecoveryToast;

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) enum Action {
    ConnectNoRoute,
    OpenProviders,
    Refresh,
    Recheck,
}

impl super::SeatView {
    fn provider_toast_feedback(&self, cx: &Context<Self>) -> Option<(&Feedback, bool)> {
        self.provider_recovery
            .as_ref()
            .filter(|feedback| {
                self.active
                    && feedback.actions != [Action::ConnectNoRoute]
                    && (self.provider_recovery_busy || self.provider_feedback_visible(cx))
            })
            .map(|feedback| (feedback, self.provider_recovery_busy))
    }

    pub(super) fn sync_provider_recovery_toast(&self, window: &Window, cx: &mut Context<Self>) {
        let current = self
            .provider_toast
            .as_ref()
            .map(|(feedback, busy)| (feedback, *busy));
        if self.provider_toast_feedback(cx) == current {
            if current.is_some() {
                self.provider_toast_failure_id
                    .replace(self.provider_recovery_id.clone());
            }
            return;
        }
        cx.defer_in(window, |view, window, cx| {
            let next = view
                .provider_toast_feedback(cx)
                .map(|(feedback, busy)| (feedback.clone(), busy));
            if view.provider_toast == next {
                if next.is_some() {
                    view.provider_toast_failure_id
                        .replace(view.provider_recovery_id.clone());
                }
                return;
            }
            view.provider_toast_failure_id =
                std::rc::Rc::new(std::cell::RefCell::new(view.provider_recovery_id.clone()));
            view.provider_toast = next.clone();
            let key = ("provider-recovery", cx.entity_id());
            let Some((feedback, busy)) = next else {
                window.remove_toast1::<ProviderRecoveryToast>(key, cx);
                return;
            };
            let mut notice = if feedback.blocks_send && !busy {
                Notice::error()
            } else {
                Notice::default()
            }
            .id1::<ProviderRecoveryToast>(key)
            .message(feedback.message.clone());
            if busy || !feedback.actions.is_empty() {
                let weak = cx.weak_entity();
                let target = view.target;
                let host = view.data.clone();
                let toast_failure_id = view.provider_toast_failure_id.clone();
                notice = notice.action(move |_, _| {
                    let button = crate::theme::toast_retry("provider-recovery-action")
                        .label(feedback.action_label.clone());
                    if busy {
                        return button
                            .loading(true)
                            .accessibility_label("Refreshing provider settings")
                            .disabled(true);
                    }
                    let failure_id = toast_failure_id.borrow().clone();
                    let weak = weak.clone();
                    let feedback = feedback.clone();
                    let host = host.clone();
                    button.on_click(move |_, window, cx| {
                        // A retained toast can outlive the seat that created it.
                        drop(weak.update(cx, |view, cx| {
                            view.retry_displayed_provider_recovery(
                                (target, &host, &failure_id),
                                &feedback,
                                window,
                                cx,
                            );
                        }));
                    })
                });
            }
            window.push_toast(notice, cx);
        });
    }

    pub(super) fn expired_provider_recovery(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<impl gpui::IntoElement> {
        let (feedback, busy) = self.provider_toast_feedback(cx)?;
        if window.has_toast1::<ProviderRecoveryToast>(("provider-recovery", cx.entity_id()), cx)
            || self.provider_toast.as_ref() != Some(&(feedback.clone(), busy))
            || busy
            || feedback.actions.is_empty()
        {
            return None;
        }
        let feedback = feedback.clone();
        let target = self.target;
        let host = self.data.clone();
        let failure_id = self.provider_recovery_id.clone();
        Some(crate::components::error_state_with_button(
            "composer-provider-content-retry".into(),
            feedback.message.clone(),
            crate::theme::toast_retry("composer-provider-content-retry")
                .label(feedback.action_label.clone())
                .on_click(cx.listener(move |view, _, window, cx| {
                    view.retry_displayed_provider_recovery(
                        (target, &host, &failure_id),
                        &feedback,
                        window,
                        cx,
                    );
                })),
            cx,
        ))
    }

    fn retry_displayed_provider_recovery(
        &mut self,
        (target, host, failure_id): (super::SeatViewTarget, &RuntimeHostData, &std::rc::Rc<()>),
        feedback: &Feedback,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.target == target
            && self.data.same_host(host)
            && std::rc::Rc::ptr_eq(&self.provider_recovery_id, failure_id)
            && self.provider_toast_feedback(cx) == Some((feedback, false))
        {
            self.run_recovery_action(0, true, window, cx);
        }
    }

    pub(super) fn dismiss_provider_recovery_toast(&mut self, cx: &mut Context<Self>) {
        if self.provider_toast.take().is_none() {
            return;
        }
        let window = self.window_handle;
        let key = ("provider-recovery", cx.entity_id());
        let seat = cx.weak_entity();
        cx.defer(move |cx| {
            if seat
                .read_with(cx, |view, _| view.provider_toast.is_some())
                .is_ok_and(|current| current)
            {
                return;
            }
            // The window may close before the seat is deactivated.
            drop(window.update(cx, |_, window, cx| {
                window.remove_toast1::<ProviderRecoveryToast>(key, cx);
            }));
        });
    }

    pub(super) fn run_recovery_action(
        &mut self,
        index: usize,
        restore_focus: bool,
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
            Action::ConnectNoRoute | Action::OpenProviders => {
                // GPUI dispatches along the focused path. A toast lives outside AppShell.
                if action == Action::OpenProviders {
                    self.focus_composer(window, cx);
                }
                window.dispatch_action(Box::new(super::OpenProviderSettings), cx);
            }
            Action::Refresh | Action::Recheck => {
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
            "Couldn’t refresh provider settings.".to_owned()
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
    if picker.selected_route_ready() || picker.signed_out_model_with_alternative().is_some() {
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
            actions: vec![Action::ConnectNoRoute],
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
            let reason = match *reason {
                "The selected model is unavailable. Refresh provider settings and try again." => {
                    "Selected model unavailable."
                }
                reason => reason,
            };
            let (message, action_label, actions) = if options_error.is_some() {
                (
                    "Couldn’t read provider settings.".to_owned(),
                    "Refresh settings".to_owned(),
                    vec![Action::Refresh],
                )
            } else if options.is_empty() {
                (
                    reason.to_owned(),
                    "Refresh settings".to_owned(),
                    vec![Action::Refresh],
                )
            } else {
                (
                    reason.to_owned(),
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

    let message = if options_error.is_some() {
        "Couldn’t read provider settings.".to_owned()
    } else {
        format!("{provider_name} profile is unavailable.")
    };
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
