use super::{
    AuthError, AuthProvider, OAuthProfileCredentialObservation, credential_reference_configured,
    remove_credential, route_credential_reference, session_state, set_credential,
    spawn_logout_operation,
};
use hull_providers::CredentialRef;

#[derive(Clone)]
struct TraceBuffer(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);

impl std::io::Write for TraceBuffer {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0
            .lock()
            .map_err(|_| std::io::Error::other("trace buffer mutex is poisoned"))?
            .extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for TraceBuffer {
    type Writer = Self;

    fn make_writer(&'a self) -> Self::Writer {
        self.clone()
    }
}

#[test]
fn stale_logout_cannot_remove_a_newer_saved_binding() {
    let directory = tempfile::tempdir().unwrap();
    let old = super::begin_auth_receipt(directory.path(), "route-a").unwrap();
    let newer = super::begin_auth_receipt(directory.path(), "route-a").unwrap();
    let reference = CredentialRef::from("synthetic-newer-binding");
    set_credential(
        directory.path(),
        AuthProvider::OpenAi,
        "route-a",
        &reference,
        Some(&newer),
    )
    .unwrap();
    assert!(remove_credential(directory.path(), "route-a", &old).is_err());
    assert_eq!(
        route_credential_reference(directory.path(), AuthProvider::OpenAi, "route-a").unwrap(),
        Some(reference)
    );
}

#[tokio::test]
async fn logout_provider_error_preserves_mapping_for_retry() {
    let directory = tempfile::tempdir().unwrap();
    let reference = CredentialRef::from("logout-partial-reference");
    set_credential(
        directory.path(),
        AuthProvider::Anthropic,
        "route-a",
        &reference,
        None,
    )
    .unwrap();

    let result = spawn_logout_operation(
        directory.path().to_owned(),
        AuthProvider::Anthropic,
        "route-a".to_owned(),
        |_, _| async { Err(AuthError::Provider) },
    )
    .await
    .unwrap();

    assert!(matches!(result, Err(AuthError::LogoutIncomplete)));
    assert_eq!(
        route_credential_reference(directory.path(), AuthProvider::Anthropic, "route-a").unwrap(),
        Some(reference)
    );
}

#[tokio::test]
async fn unconfirmed_openai_revocation_clears_route_and_reports_uncertainty() {
    let directory = tempfile::tempdir().unwrap();
    let reference = CredentialRef::from("revocation-unconfirmed-reference");
    set_credential(
        directory.path(),
        AuthProvider::OpenAi,
        "route-a",
        &reference,
        None,
    )
    .unwrap();

    let result = spawn_logout_operation(
        directory.path().to_owned(),
        AuthProvider::OpenAi,
        "route-a".to_owned(),
        |_, _| async { Err(AuthError::RevocationUnconfirmed) },
    )
    .await
    .unwrap();

    assert!(matches!(result, Err(AuthError::RevocationUnconfirmed)));
    assert!(
        route_credential_reference(directory.path(), AuthProvider::OpenAi, "route-a")
            .unwrap()
            .is_none()
    );
}

#[test]
fn observation_serialization_excludes_credentials_and_marks_expired_access_only() {
    let observation = OAuthProfileCredentialObservation {
        route_id: "route-a".to_owned(),
        provider: AuthProvider::Anthropic,
        observed_at_unix_seconds: 20,
        state: session_state(19, 20),
    };
    let value = serde_json::to_value(observation).unwrap();
    let text = value.to_string();

    assert_eq!(value["route_id"], "route-a");
    assert_eq!(value["observed_at_unix_seconds"], 20);
    assert_eq!(value["state"]["state"], "saved_session");
    assert_eq!(value["state"]["access_token_expired"], true);
    assert!(!text.contains("refresh_token"));
    assert!(!text.contains("opaque-client-ref"));
    assert!(!text.contains("refresh-token-value"));
}

#[test]
fn credential_reference_status_reads_only_local_metadata() {
    let directory = tempfile::tempdir().unwrap();
    assert!(
        !credential_reference_configured(directory.path(), AuthProvider::OpenAi, "route-a")
            .unwrap()
    );

    set_credential(
        directory.path(),
        AuthProvider::OpenAi,
        "route-a",
        &CredentialRef::from("opaque-client-ref"),
        None,
    )
    .unwrap();
    assert!(
        credential_reference_configured(directory.path(), AuthProvider::OpenAi, "route-a").unwrap()
    );
}

#[test]
fn auth_metadata_keeps_opaque_refs_per_route_profile() {
    let directory = tempfile::tempdir().unwrap();
    let reference = CredentialRef::from("opaque-client-ref");
    set_credential(
        directory.path(),
        AuthProvider::OpenAi,
        "route-a",
        &reference,
        None,
    )
    .unwrap();
    assert_eq!(
        route_credential_reference(directory.path(), AuthProvider::OpenAi, "route-a")
            .unwrap()
            .unwrap()
            .as_str(),
        "opaque-client-ref"
    );
    assert!(
        route_credential_reference(directory.path(), AuthProvider::Anthropic, "route-a").is_err()
    );
    assert!(
        route_credential_reference(directory.path(), AuthProvider::OpenAi, "route-b")
            .unwrap()
            .is_none()
    );
    let bytes = std::fs::read(directory.path().join("provider-auth.json")).unwrap();
    let text = String::from_utf8(bytes).unwrap();
    assert!(!text.contains("access_token"));
    assert!(!text.contains("refresh_token"));
}

#[test]
fn concurrent_metadata_saves_and_remove_preserve_other_profiles() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    let original = CredentialRef::from("initial-ref");
    set_credential(root, AuthProvider::OpenAi, "keep", &original, None).unwrap();
    set_credential(root, AuthProvider::OpenAi, "remove", &original, None).unwrap();
    let barrier = std::sync::Barrier::new(3);
    std::thread::scope(|scope| {
        for (provider, profile, reference) in [
            (AuthProvider::OpenAi, "one", "first-ref"),
            (AuthProvider::Anthropic, "two", "second-ref"),
        ] {
            let barrier = &barrier;
            scope.spawn(move || {
                barrier.wait();
                set_credential(
                    root,
                    provider,
                    profile,
                    &CredentialRef::from(reference),
                    None,
                )
                .unwrap();
            });
        }
        scope.spawn(|| {
            barrier.wait();
            let receipt = super::begin_auth_receipt(root, "remove").unwrap();
            remove_credential(root, "remove", &receipt).unwrap();
        });
    });
    assert_eq!(
        route_credential_reference(root, AuthProvider::OpenAi, "keep").unwrap(),
        Some(original)
    );
    assert_eq!(
        route_credential_reference(root, AuthProvider::OpenAi, "one").unwrap(),
        Some(CredentialRef::from("first-ref"))
    );
    assert_eq!(
        route_credential_reference(root, AuthProvider::Anthropic, "two").unwrap(),
        Some(CredentialRef::from("second-ref"))
    );
    assert!(
        route_credential_reference(root, AuthProvider::OpenAi, "remove")
            .unwrap()
            .is_none()
    );
}

#[test]
fn provider_auth_failures_log_only_finite_stages_and_safe_classes() {
    let trace_bytes = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::WARN)
        .with_ansi(false)
        .without_time()
        .with_writer(TraceBuffer(trace_bytes.clone()))
        .finish();
    let other_error = super::OAuthError::OtherCause(std::sync::Arc::new(std::io::Error::other(
        "private provider detail",
    )));

    let errors = tracing::subscriber::with_default(subscriber, || {
        let begin = super::provider_auth_failure("begin", &other_error);
        let complete = super::provider_auth_failure("complete", &super::OAuthError::Other);
        super::log_auth_failure("metadata", "read_failed");
        super::log_auth_failure("metadata", "write_failed");
        (begin, complete)
    });

    assert_eq!(
        errors.0.to_string(),
        "provider authentication failed; try again"
    );
    assert_eq!(errors.1.to_string(), errors.0.to_string());
    let diagnostics = String::from_utf8(trace_bytes.lock().unwrap().clone()).unwrap();
    assert!(diagnostics.contains("stage=\"begin\""));
    assert!(diagnostics.contains("stage=\"complete\""));
    assert!(diagnostics.contains("stage=\"metadata\""));
    assert!(diagnostics.contains("error_class=\"other\""));
    assert!(diagnostics.contains("error_class=\"read_failed\""));
    assert!(diagnostics.contains("error_class=\"write_failed\""));
    assert!(!diagnostics.contains("private provider detail"));
}
