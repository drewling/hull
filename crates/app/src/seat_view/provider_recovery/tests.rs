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
fn provider_recovery_feedback_offers_the_matching_action_and_blocks_send() {
    let options = vec![
        option("openai_siwc", "OpenAI"),
        option("anthropic_subscription_oauth", "Anthropic"),
    ];
    let feedback = from_status(&ProviderRecoveryStatus::NoRoute, &options, false)
        .expect("missing route has recovery guidance");

    assert_eq!(feedback.message, "Connect a provider to start work.");
    assert_eq!(feedback.action_label, "Connect");
    assert_eq!(feedback.actions, vec![Action::ConnectNoRoute]);
    assert!(feedback.blocks_send);

    let feedback = from_status(
        &ProviderRecoveryStatus::CredentialsMissing {
            route_id: RouteId::from("anthropic_subscription_oauth"),
            provider: AuthProvider::Anthropic,
            provider_name: "Anthropic",
        },
        &options,
        false,
    )
    .expect("missing credentials have recovery guidance");
    assert_eq!(feedback.message, "Connect Anthropic to start work.");
    assert_eq!(feedback.action_label, "Connect");
    assert_eq!(feedback.actions, vec![Action::OpenProviders]);
    assert!(feedback.blocks_send);

    for status in [
        ProviderRecoveryStatus::NoRoute,
        ProviderRecoveryStatus::Unavailable {
            reason: PROVIDER_CHECK_FAILED_MESSAGE,
        },
    ] {
        let feedback =
            from_status(&status, &[], true).expect("failed provider checks need recovery guidance");

        assert_eq!(feedback.message, "Couldn’t check providers.");
        assert_eq!(feedback.action_label, "Try again");
        assert_eq!(feedback.actions, vec![Action::Recheck]);
        assert!(feedback.blocks_send);
    }
}
