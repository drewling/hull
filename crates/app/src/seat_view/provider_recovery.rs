//! Pre-send provider recovery only. Submitted messages remain attached to their persisted run.
//! Completion failures are not inferred here or replayed automatically.

use hull_core::CommandId;
use hull_runtime::{
    PROVIDER_CHECK_FAILED_MESSAGE, ProviderConnectOutcome, ProviderConnectionError,
    ProviderConnectionOption, ProviderRecoveryStatus, ProviderRouteSelectionOutcome, RouteId,
};

use crate::runtime_data::RuntimeHostData;

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) enum Action {
    OpenSettings,
    Connect {
        route_id: RouteId,
        provider_name: &'static str,
    },
    UseRoute {
        route_id: RouteId,
        provider_name: &'static str,
    },
    Refresh {
        provider_name: &'static str,
    },
}

impl Action {
    pub(super) fn provider_name(&self) -> &'static str {
        match self {
            Self::OpenSettings => "provider",
            Self::Connect { provider_name, .. }
            | Self::UseRoute { provider_name, .. }
            | Self::Refresh { provider_name, .. } => provider_name,
        }
    }
}

pub(super) enum OperationResult {
    OpenSettings,
    Connected(Result<ProviderConnectOutcome, String>),
    Selected(Result<ProviderRouteSelectionOutcome, String>),
    Refreshed(Result<(), String>),
}

pub(super) async fn perform_action(data: RuntimeHostData, action: Action) -> OperationResult {
    let request_id = CommandId::new();
    match action {
        Action::OpenSettings => OperationResult::OpenSettings,
        Action::Connect { route_id, .. } => {
            let result = data.connect_provider(route_id).await.map_err(|error| {
                report_operation_failure(request_id, "connect", &error);
                error.to_string()
            });
            OperationResult::Connected(result)
        }
        Action::UseRoute { route_id, .. } => {
            let result = data.use_provider_route(route_id).await.map_err(|error| {
                report_operation_failure(request_id, "use_route", &error);
                error.to_string()
            });
            OperationResult::Selected(result)
        }
        Action::Refresh { .. } => {
            let result = data
                .refresh_provider_routes()
                .await
                .map(|_| ())
                .map_err(|error| {
                    report_operation_failure(request_id, "refresh", &error);
                    error.to_string()
                });
            OperationResult::Refreshed(result)
        }
    }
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
    let connect_actions = || {
        options
            .iter()
            .map(|option| Action::Connect {
                route_id: option.route_id.clone(),
                provider_name: option.provider_name,
            })
            .collect::<Vec<_>>()
    };
    match status {
        ProviderRecoveryStatus::NoRoute => {
            let (message, action_label, actions) = if options_error.is_some() {
                (
                    PROVIDER_CHECK_FAILED_MESSAGE.to_owned(),
                    "Refresh settings".to_owned(),
                    vec![Action::Refresh {
                        provider_name: "provider",
                    }],
                )
            } else if options.is_empty() {
                (
                    "Add a provider in Settings to start work.".to_owned(),
                    "Open Settings".to_owned(),
                    vec![Action::OpenSettings],
                )
            } else {
                (
                    format!(
                        "Connect {} to start work.",
                        options
                            .iter()
                            .map(|option| option.provider_name)
                            .collect::<Vec<_>>()
                            .join(" or ")
                    ),
                    "Configure provider".to_owned(),
                    connect_actions(),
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
                    vec![Action::Refresh {
                        provider_name: "provider",
                    }],
                )
            } else if options.is_empty() {
                (
                    (*reason).to_owned(),
                    "Refresh settings".to_owned(),
                    vec![Action::Refresh {
                        provider_name: "provider",
                    }],
                )
            } else {
                (
                    (*reason).to_owned(),
                    "Choose provider".to_owned(),
                    connect_actions(),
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
    let actions = options
        .iter()
        .filter(|option| &option.route_id == route_id)
        .map(|option| Action::Connect {
            route_id: option.route_id.clone(),
            provider_name: option.provider_name,
        })
        .collect::<Vec<_>>();
    let (message, action_label, actions) = if actions.is_empty() {
        let message = options_error.map_or_else(
            || format!("The {provider_name} sign-in profile is no longer available. Refresh provider settings and try again."),
            |error| format!("Sign in to {provider_name} to start work. {error}"),
        );
        (
            message,
            "Refresh settings".to_owned(),
            vec![Action::Refresh { provider_name }],
        )
    } else {
        (
            format!("Sign in to {provider_name} to start work."),
            "Sign in".to_owned(),
            actions,
        )
    };
    Feedback {
        message,
        action_label,
        actions,
        blocks_send: true,
    }
}

pub(super) fn connect_outcome(
    outcome: ProviderConnectOutcome,
    options: &[ProviderConnectionOption],
    fallback_provider: &'static str,
) -> Feedback {
    match outcome {
        ProviderConnectOutcome::ConfiguredRouteSelected { route_id } => {
            let provider_name = provider_name(&route_id, options).unwrap_or(fallback_provider);
            Feedback {
                message: format!(
                    "Signed in to {provider_name}. This route is selected for new work."
                ),
                action_label: String::new(),
                actions: Vec::new(),
                blocks_send: false,
            }
        }
        ProviderConnectOutcome::ConnectedButNotSelected {
            connected_route, ..
        } => {
            let provider_name =
                provider_name(&connected_route, options).unwrap_or(fallback_provider);
            Feedback {
                message: format!("{provider_name} connected. Your current route is unchanged."),
                action_label: format!("Use {provider_name}"),
                actions: vec![Action::UseRoute {
                    route_id: connected_route,
                    provider_name,
                }],
                blocks_send: false,
            }
        }
        ProviderConnectOutcome::ConnectedButProfileChanged {
            connected_route, ..
        } => {
            let provider_name =
                provider_name(&connected_route, options).unwrap_or(fallback_provider);
            Feedback {
                message: format!("{provider_name} connected, but its route profile changed."),
                action_label: "Refresh settings".to_owned(),
                actions: vec![Action::Refresh { provider_name }],
                blocks_send: true,
            }
        }
        ProviderConnectOutcome::ConnectedButRefreshFailed {
            connected_route,
            reason,
        } => {
            let provider_name =
                provider_name(&connected_route, options).unwrap_or(fallback_provider);
            Feedback {
                message: format!(
                    "{provider_name} connected, but provider settings could not refresh. {reason}"
                ),
                action_label: "Refresh settings".to_owned(),
                actions: vec![Action::Refresh { provider_name }],
                blocks_send: true,
            }
        }
    }
}

pub(super) fn selection_outcome(
    outcome: ProviderRouteSelectionOutcome,
    options: &[ProviderConnectionOption],
    fallback_provider: &'static str,
    current_status: &ProviderRecoveryStatus,
) -> Feedback {
    match outcome {
        ProviderRouteSelectionOutcome::Selected { route_id } => {
            let provider_name = provider_name(&route_id, options).unwrap_or(fallback_provider);
            Feedback {
                message: format!("{provider_name} is selected for new work."),
                action_label: String::new(),
                actions: Vec::new(),
                blocks_send: false,
            }
        }
        ProviderRouteSelectionOutcome::SelectionChanged {
            requested_route,
            selected_route,
        } => {
            let selected_provider = selected_route
                .as_ref()
                .and_then(|route_id| provider_name(route_id, options))
                .or_else(|| {
                    selected_route
                        .as_ref()
                        .and_then(|route_id| match current_status {
                            ProviderRecoveryStatus::CredentialsMissing {
                                route_id: current,
                                provider_name,
                                ..
                            }
                            | ProviderRecoveryStatus::Configured {
                                route_id: current,
                                provider_name,
                                ..
                            } if current == route_id => Some(*provider_name),
                            _ => None,
                        })
                });
            let message = match (selected_route, selected_provider) {
                (Some(_), Some(selected_provider)) => format!(
                    "{selected_provider} is currently selected. {fallback_provider} was not selected because provider settings changed."
                ),
                (Some(_), None) => format!(
                    "A different provider route is currently selected. {fallback_provider} was not selected."
                ),
                (None, _) => format!(
                    "No provider route is currently selected. {fallback_provider} was not selected because provider settings changed."
                ),
            };
            Feedback {
                message,
                action_label: format!("Use {fallback_provider}"),
                actions: vec![Action::UseRoute {
                    route_id: requested_route,
                    provider_name: fallback_provider,
                }],
                blocks_send: true,
            }
        }
        ProviderRouteSelectionOutcome::SavedButRefreshFailed { route_id, reason } => {
            let provider_name = provider_name(&route_id, options).unwrap_or(fallback_provider);
            Feedback {
                message: format!(
                    "{provider_name} was saved as the default, but active provider settings could not refresh. {reason}"
                ),
                action_label: "Refresh settings".to_owned(),
                actions: vec![Action::Refresh { provider_name }],
                blocks_send: true,
            }
        }
    }
}

pub(super) fn operation_error(message: String, action: Action) -> Feedback {
    Feedback {
        message,
        action_label: "Try again".to_owned(),
        actions: vec![action],
        blocks_send: true,
    }
}

pub(super) fn success_feedback(action: &Action, provider_name: &'static str) -> Feedback {
    let message = match action {
        Action::OpenSettings => {
            return Feedback {
                message: "Open Settings to continue.".to_owned(),
                action_label: "Open Settings".to_owned(),
                actions: vec![Action::OpenSettings],
                blocks_send: true,
            };
        }
        Action::Connect { .. } => {
            format!(
                "Signed in to {provider_name}. Provider acceptance is checked when work starts."
            )
        }
        Action::UseRoute { .. } => {
            format!(
                "{provider_name} is selected for new work. Provider acceptance is checked when work starts."
            )
        }
        Action::Refresh { .. } => "Provider settings refreshed.".to_owned(),
    };
    Feedback {
        message,
        action_label: String::new(),
        actions: Vec::new(),
        blocks_send: false,
    }
}

fn provider_name(route_id: &RouteId, options: &[ProviderConnectionOption]) -> Option<&'static str> {
    options
        .iter()
        .find(|option| &option.route_id == route_id)
        .map(|option| option.provider_name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use hull_runtime::{HostProviderConfigError, auth::AuthProvider};
    use std::{
        io,
        sync::{Arc, Mutex},
    };
    use tracing_subscriber::fmt::MakeWriter;

    #[derive(Clone, Default)]
    struct CapturedLog(Arc<Mutex<Vec<u8>>>);

    impl<'a> MakeWriter<'a> for CapturedLog {
        type Writer = Self;

        fn make_writer(&'a self) -> Self::Writer {
            self.clone()
        }
    }

    impl io::Write for CapturedLog {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.0
                .lock()
                .map_err(|_| io::Error::other("log capture lock poisoned"))?
                .extend_from_slice(bytes);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn recovery_failure_log_correlates_safe_class_without_source_text() {
        let writer = CapturedLog::default();
        let subscriber = tracing_subscriber::fmt()
            .with_ansi(false)
            .without_time()
            .with_writer(writer.clone())
            .finish();
        let request_id = CommandId::new();
        let error = ProviderConnectionError::Configuration(HostProviderConfigError::Read(
            io::Error::other("provider-secret-sentinel"),
        ));

        tracing::subscriber::with_default(subscriber, || {
            report_operation_failure(request_id, "connect", &error);
        });

        let output = String::from_utf8(writer.0.lock().unwrap().clone()).unwrap();
        assert!(output.contains(&request_id.to_string()));
        assert!(output.contains("action=\"connect\""));
        assert!(output.contains("failure_class=\"configuration\""));
        assert!(!output.contains("provider-secret-sentinel"));
    }

    fn option(route: &str, provider_name: &'static str) -> ProviderConnectionOption {
        ProviderConnectionOption {
            route_id: RouteId::from(route),
            provider: AuthProvider::OpenAi,
            provider_name,
            selected: false,
        }
    }

    #[test]
    fn missing_route_offers_only_configured_provider_profiles() {
        let options = vec![option("openai_siwc", "OpenAI")];
        let feedback = from_status(&ProviderRecoveryStatus::NoRoute, &options, None)
            .expect("missing route has recovery guidance");

        assert_eq!(feedback.message, "Connect OpenAI to start work.");
        assert_eq!(feedback.action_label, "Configure provider");
        assert_eq!(
            feedback.actions,
            vec![Action::Connect {
                route_id: RouteId::from("openai_siwc"),
                provider_name: "OpenAI",
            }]
        );
        assert!(feedback.blocks_send);
    }

    #[test]
    fn missing_route_without_profiles_offers_settings() {
        let feedback = from_status(&ProviderRecoveryStatus::NoRoute, &[], None)
            .expect("missing route has recovery guidance");

        assert_eq!(feedback.action_label, "Open Settings");
        assert_eq!(feedback.actions, vec![Action::OpenSettings]);
        assert!(feedback.blocks_send);
    }

    #[test]
    fn missing_credentials_signs_in_to_the_selected_route_only() {
        let route = RouteId::from("anthropic_subscription_oauth");
        let options = vec![
            option("openai_siwc", "OpenAI"),
            option("anthropic_subscription_oauth", "Anthropic"),
        ];
        let feedback = from_status(
            &ProviderRecoveryStatus::CredentialsMissing {
                route_id: route.clone(),
                provider: AuthProvider::Anthropic,
                provider_name: "Anthropic",
            },
            &options,
            None,
        )
        .expect("missing credentials have recovery guidance");

        assert_eq!(feedback.message, "Sign in to Anthropic to start work.");
        assert_eq!(
            feedback.actions,
            vec![Action::Connect {
                route_id: route,
                provider_name: "Anthropic",
            }]
        );
        assert!(feedback.blocks_send);
    }

    #[test]
    fn missing_credentials_for_removed_profile_offers_settings_refresh() {
        let feedback = from_status(
            &ProviderRecoveryStatus::CredentialsMissing {
                route_id: RouteId::from("anthropic_subscription_oauth"),
                provider: AuthProvider::Anthropic,
                provider_name: "Anthropic",
            },
            &[],
            None,
        )
        .expect("stale route needs a refresh path");

        assert!(
            feedback
                .message
                .contains("sign-in profile is no longer available")
        );
        assert_eq!(feedback.action_label, "Refresh settings");
        assert!(matches!(
            feedback.actions.as_slice(),
            [Action::Refresh { .. }]
        ));
        assert!(feedback.blocks_send);
    }

    #[test]
    fn configured_credentials_do_not_claim_live_provider_availability() {
        assert!(
            from_status(
                &ProviderRecoveryStatus::Configured {
                    route_id: RouteId::from("openai_siwc"),
                    provider_name: "OpenAI",
                    has_credential_metadata: true,
                },
                &[],
                None,
            )
            .is_none()
        );
    }

    #[test]
    fn configured_route_without_hull_credential_metadata_is_not_assumed_blocked() {
        assert!(
            from_status(
                &ProviderRecoveryStatus::Configured {
                    route_id: RouteId::from("custom_api_key_route"),
                    provider_name: "Custom provider",
                    has_credential_metadata: false,
                },
                &[],
                None,
            )
            .is_none()
        );
    }

    #[test]
    fn unavailable_route_shows_safe_reason_and_does_not_hide_configured_choices() {
        let options = vec![option("anthropic_subscription_oauth", "Anthropic")];
        let feedback = from_status(
            &ProviderRecoveryStatus::Unavailable {
                reason: "The selected provider route is unavailable. Refresh provider settings and try again.",
            },
            &options,
            None,
        )
        .expect("unavailable route has recovery guidance");

        assert!(feedback.message.contains("Refresh provider settings"));
        assert_eq!(feedback.actions.len(), 1);
        assert!(feedback.blocks_send);
    }

    #[test]
    fn unavailable_route_with_options_error_offers_refresh() {
        let feedback = from_status(
            &ProviderRecoveryStatus::Unavailable {
                reason: "The selected provider route is unavailable.",
            },
            &[],
            Some("Provider route configuration could not be read."),
        )
        .expect("unavailable route has recovery guidance");

        assert!(
            feedback
                .message
                .contains("Provider route configuration could not be read.")
        );
        assert_eq!(feedback.action_label, "Refresh settings");
        assert!(matches!(
            feedback.actions.as_slice(),
            [Action::Refresh { .. }]
        ));
        assert!(feedback.blocks_send);
    }

    #[test]
    fn failed_provider_check_uses_approved_guidance_without_appending_error_details() {
        for status in [
            ProviderRecoveryStatus::NoRoute,
            ProviderRecoveryStatus::Unavailable {
                reason: PROVIDER_CHECK_FAILED_MESSAGE,
            },
        ] {
            let feedback = from_status(&status, &[], Some("provider configuration read failed"))
                .expect("failed provider checks need recovery guidance");

            assert_eq!(feedback.message, PROVIDER_CHECK_FAILED_MESSAGE);
            assert_eq!(feedback.action_label, "Refresh settings");
            assert!(matches!(
                feedback.actions.as_slice(),
                [Action::Refresh { .. }]
            ));
            assert!(feedback.blocks_send);
        }
    }

    #[test]
    fn connecting_an_explicit_alternate_never_claims_it_became_selected() {
        let options = vec![option("anthropic_subscription_oauth", "Anthropic")];
        let feedback = connect_outcome(
            ProviderConnectOutcome::ConnectedButNotSelected {
                connected_route: RouteId::from("anthropic_subscription_oauth"),
                selected_route: Some(RouteId::from("openai_siwc")),
            },
            &options,
            "Anthropic",
        );

        assert_eq!(
            feedback.message,
            "Anthropic connected. Your current route is unchanged."
        );
        assert_eq!(feedback.action_label, "Use Anthropic");
        assert!(matches!(
            feedback.actions.as_slice(),
            [Action::UseRoute { .. }]
        ));
        assert!(!feedback.blocks_send);
    }

    #[test]
    fn concurrent_route_change_reports_authoritative_selection_and_keeps_recovery_action() {
        let requested_route = RouteId::from("anthropic_subscription_oauth");
        let selected_route = RouteId::from("openai_siwc");
        let options = vec![option("anthropic_subscription_oauth", "Anthropic")];
        let current_status = ProviderRecoveryStatus::Configured {
            route_id: selected_route,
            provider_name: "OpenAI",
            has_credential_metadata: true,
        };
        let feedback = selection_outcome(
            ProviderRouteSelectionOutcome::SelectionChanged {
                requested_route: requested_route.clone(),
                selected_route: Some(RouteId::from("openai_siwc")),
            },
            &options,
            "Anthropic",
            &current_status,
        );

        assert!(feedback.message.contains("OpenAI is currently selected"));
        assert!(feedback.message.contains("Anthropic was not selected"));
        assert_eq!(feedback.action_label, "Use Anthropic");
        assert!(matches!(
            feedback.actions.as_slice(),
            [Action::UseRoute { route_id, .. }] if *route_id == requested_route
        ));
        assert!(feedback.blocks_send);
    }

    #[test]
    fn concurrent_route_change_with_no_default_does_not_claim_selection() {
        let feedback = selection_outcome(
            ProviderRouteSelectionOutcome::SelectionChanged {
                requested_route: RouteId::from("anthropic_subscription_oauth"),
                selected_route: None,
            },
            &[],
            "Anthropic",
            &ProviderRecoveryStatus::NoRoute,
        );

        assert!(
            feedback
                .message
                .contains("No provider route is currently selected")
        );
        assert!(feedback.message.contains("Anthropic was not selected"));
        assert_eq!(feedback.action_label, "Use Anthropic");
        assert!(feedback.blocks_send);
    }

    #[test]
    fn saved_selection_with_failed_refresh_offers_refresh_not_false_success() {
        let feedback = selection_outcome(
            ProviderRouteSelectionOutcome::SavedButRefreshFailed {
                route_id: RouteId::from("anthropic_subscription_oauth"),
                reason: "The route was saved, but Hull could not refresh. Refresh settings and try again.",
            },
            &[],
            "Anthropic",
            &ProviderRecoveryStatus::Unavailable {
                reason: PROVIDER_CHECK_FAILED_MESSAGE,
            },
        );

        assert!(
            feedback
                .message
                .contains("Anthropic was saved as the default")
        );
        assert!(
            feedback
                .message
                .contains("active provider settings could not refresh")
        );
        assert_eq!(feedback.action_label, "Refresh settings");
        assert!(matches!(
            feedback.actions.as_slice(),
            [Action::Refresh { .. }]
        ));
        assert!(feedback.blocks_send);
    }

    #[test]
    fn generic_login_error_offers_retry_without_claiming_cancellation() {
        let feedback = operation_error(
            "provider authentication failed; check Keychain access and try again".to_owned(),
            Action::Connect {
                route_id: RouteId::from("openai_siwc"),
                provider_name: "OpenAI",
            },
        );

        assert_eq!(feedback.action_label, "Try again");
        assert!(!feedback.message.to_lowercase().contains("cancel"));
        assert!(matches!(
            feedback.actions.as_slice(),
            [Action::Connect { provider_name, .. }] if *provider_name == "OpenAI"
        ));
        assert!(feedback.blocks_send);
    }

    #[test]
    fn successful_login_with_failed_runtime_refresh_offers_refresh_not_relogin() {
        let feedback = connect_outcome(
            ProviderConnectOutcome::ConnectedButRefreshFailed {
                connected_route: RouteId::from("anthropic_subscription_oauth"),
                reason: "Provider sign-in completed, but Hull could not refresh. Refresh settings and retry.",
            },
            &[],
            "Anthropic",
        );

        assert!(feedback.message.contains("Anthropic connected"));
        assert!(feedback.message.contains("Provider sign-in completed"));
        assert_eq!(feedback.action_label, "Refresh settings");
        assert!(matches!(
            feedback.actions.as_slice(),
            [Action::Refresh { provider_name }] if *provider_name == "Anthropic"
        ));
        assert!(feedback.blocks_send);
    }
}
