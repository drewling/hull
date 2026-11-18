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
        report_operation_failure(request_id, "refresh", &error);
    });

    let output = String::from_utf8(writer.0.lock().unwrap().clone()).unwrap();
    assert!(output.contains(&request_id.to_string()));
    assert!(output.contains("action=\"refresh\""));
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
fn no_route_with_profiles_offers_one_connect_action_to_settings() {
    let options = vec![
        option("openai_siwc", "OpenAI"),
        option("anthropic_subscription_oauth", "Anthropic"),
    ];
    let feedback = from_status(&ProviderRecoveryStatus::NoRoute, &options, None)
        .expect("missing route has recovery guidance");

    assert_eq!(feedback.message, "Connect a provider to start work.");
    assert_eq!(feedback.action_label, "Connect");
    assert_eq!(feedback.actions, vec![Action::OpenSettings]);
    assert!(feedback.blocks_send);
}

#[test]
fn no_route_without_profiles_still_offers_connect_to_settings() {
    let feedback = from_status(&ProviderRecoveryStatus::NoRoute, &[], None)
        .expect("missing route has recovery guidance");

    assert_eq!(feedback.action_label, "Connect");
    assert_eq!(feedback.actions, vec![Action::OpenSettings]);
    assert!(feedback.blocks_send);
}

#[test]
fn missing_credentials_with_profile_offers_connect_to_settings() {
    let options = vec![
        option("openai_siwc", "OpenAI"),
        option("anthropic_subscription_oauth", "Anthropic"),
    ];
    let feedback = from_status(
        &ProviderRecoveryStatus::CredentialsMissing {
            route_id: RouteId::from("anthropic_subscription_oauth"),
            provider: AuthProvider::Anthropic,
            provider_name: "Anthropic",
        },
        &options,
        None,
    )
    .expect("missing credentials have recovery guidance");

    assert_eq!(feedback.message, "Connect Anthropic to start work.");
    assert_eq!(feedback.action_label, "Connect");
    assert_eq!(feedback.actions, vec![Action::OpenSettings]);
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
            .contains("connection profile is no longer available")
    );
    assert_eq!(feedback.action_label, "Refresh settings");
    assert_eq!(feedback.actions, vec![Action::Refresh]);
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
fn unavailable_route_with_profiles_offers_connect_to_settings() {
    let options = vec![option("anthropic_subscription_oauth", "Anthropic")];
    let feedback = from_status(
        &ProviderRecoveryStatus::Unavailable {
            reason: "The selected model is unavailable. Refresh provider settings and try again.",
        },
        &options,
        None,
    )
    .expect("unavailable route has recovery guidance");

    assert!(feedback.message.contains("Refresh provider settings"));
    assert_eq!(feedback.action_label, "Connect");
    assert_eq!(feedback.actions, vec![Action::OpenSettings]);
    assert!(feedback.blocks_send);
}

#[test]
fn unavailable_route_with_options_error_offers_refresh() {
    let feedback = from_status(
        &ProviderRecoveryStatus::Unavailable {
            reason: "The selected model is unavailable.",
        },
        &[],
        Some("Provider settings could not be read."),
    )
    .expect("unavailable route has recovery guidance");

    assert!(
        feedback
            .message
            .contains("Provider settings could not be read.")
    );
    assert_eq!(feedback.action_label, "Refresh settings");
    assert_eq!(feedback.actions, vec![Action::Refresh]);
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
        assert_eq!(feedback.actions, vec![Action::Refresh]);
        assert!(feedback.blocks_send);
    }
}
