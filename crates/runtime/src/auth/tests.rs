use super::{
    AuthError, AuthProvider, CredentialLookupUnavailable, CredentialUninspectable,
    OAuthCredentialObservationState, OAuthProfileCredentialObservation, classify_auth_error,
    classify_lookup_error, credential_for_async, credential_reference_configured, metadata_worker,
    observe_oauth_profile_credentials, open_browser_with, read_metadata, remove_credential,
    route_credential_reference, session_state, set_credential, set_credential_async,
    spawn_logout_operation,
};
use hull_providers::CredentialRef;
use std::fs;

#[test]
fn sign_in_reports_a_missing_default_keychain_without_exposing_the_cause() {
    use hull_providers::adapters::OAuthError;
    use std::sync::Arc;

    let cause = Arc::new(std::io::Error::other("private keychain detail"));
    let missing =
        super::provider_auth_failure("begin", &OAuthError::NoDefaultKeychainCause(cause.clone()));
    assert!(matches!(missing, AuthError::NoDefaultKeychain));
    assert_eq!(
        missing.to_string(),
        "No default Keychain is available. Set a default Keychain in Keychain Access, then try again."
    );
    let denied = super::provider_auth_failure("complete", &OAuthError::KeychainDeniedCause(cause));
    assert!(matches!(denied, AuthError::Provider));
    assert!(matches!(
        super::provider_auth_failure("begin", &OAuthError::Other),
        AuthError::Provider
    ));
}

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

#[tokio::test]
async fn route_retry_selects_saved_profile_when_clean_install_default_is_unusable() {
    let directory = tempfile::tempdir().unwrap();
    let data_dir = directory.path().join("data");
    fs::create_dir_all(&data_dir).unwrap();

    let route_id = crate::RouteId::from("anthropic_subscription_oauth");
    set_credential(
        &data_dir,
        AuthProvider::Anthropic,
        route_id.as_str(),
        &CredentialRef::from("synthetic-route-retry-reference"),
        None,
    )
    .unwrap();

    let runtime = crate::Runtime::new_with_tools(
        crate::Store::open(directory.path().join("store.sqlite")).unwrap(),
        directory.path().join("artifacts"),
        None,
        Vec::new(),
        Vec::new(),
        Vec::new(),
        None,
    )
    .unwrap();

    let settings = runtime
        .retry_provider_routes_locked(&data_dir, &route_id, None)
        .unwrap();
    assert_eq!(settings.default_route, Some(route_id));

    runtime.shutdown(crate::ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn route_retry_replaces_a_default_route_that_was_removed() {
    let directory = tempfile::tempdir().unwrap();
    let data_dir = directory.path().join("data");
    fs::create_dir_all(&data_dir).unwrap();
    crate::initialize_host_provider_routes(&data_dir).unwrap();
    let path = crate::host_provider_routes_path(&data_dir);
    let mut config: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    config["default_route"] = serde_json::Value::String("removed-route".to_owned());
    fs::write(&path, serde_json::to_vec(&config).unwrap()).unwrap();

    let route_id = crate::RouteId::from("anthropic_subscription_oauth");
    set_credential(
        &data_dir,
        AuthProvider::Anthropic,
        route_id.as_str(),
        &CredentialRef::from("synthetic-removed-default-reference"),
        None,
    )
    .unwrap();
    let runtime = crate::Runtime::new_with_tools(
        crate::Store::open(directory.path().join("store.sqlite")).unwrap(),
        directory.path().join("artifacts"),
        None,
        Vec::new(),
        Vec::new(),
        Vec::new(),
        None,
    )
    .unwrap();

    let settings = runtime
        .retry_provider_routes_locked(
            &data_dir,
            &route_id,
            Some(crate::RouteId::from("removed-route")),
        )
        .unwrap();
    assert_eq!(settings.default_route, Some(route_id));
    runtime.shutdown(crate::ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn route_retry_preserves_a_configured_existing_default() {
    let directory = tempfile::tempdir().unwrap();
    let data_dir = directory.path().join("data");
    fs::create_dir_all(&data_dir).unwrap();
    crate::initialize_host_provider_routes(&data_dir).unwrap();
    set_credential(
        &data_dir,
        AuthProvider::OpenAi,
        "openai_siwc",
        &CredentialRef::from("synthetic-valid-default-reference"),
        None,
    )
    .unwrap();
    let route_id = crate::RouteId::from("anthropic_subscription_oauth");
    set_credential(
        &data_dir,
        AuthProvider::Anthropic,
        route_id.as_str(),
        &CredentialRef::from("synthetic-connected-reference"),
        None,
    )
    .unwrap();
    let runtime = crate::Runtime::new_with_tools(
        crate::Store::open(directory.path().join("store.sqlite")).unwrap(),
        directory.path().join("artifacts"),
        None,
        Vec::new(),
        Vec::new(),
        Vec::new(),
        None,
    )
    .unwrap();

    let settings = runtime
        .retry_provider_routes_locked(
            &data_dir,
            &route_id,
            Some(crate::RouteId::from("openai_siwc")),
        )
        .unwrap();
    assert_eq!(
        settings.default_route,
        Some(crate::RouteId::from("openai_siwc"))
    );
    runtime.shutdown(crate::ShutdownMode::Drain).await.unwrap();
}

#[test]
fn unsupported_provider_names_the_supported_choices() {
    assert_eq!(
        AuthProvider::parse("unknown").unwrap_err().to_string(),
        "unsupported provider 'unknown'; choose 'openai' or 'anthropic'"
    );
}

#[test]
fn superseded_auth_receipt_cannot_commit_credential_mutation() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let directory = tempfile::tempdir().unwrap();
    let stale = super::begin_auth_receipt(directory.path(), "route-a").unwrap();
    let current = super::begin_auth_receipt(directory.path(), "route-a").unwrap();
    let mutations = std::sync::Arc::new(AtomicUsize::new(0));
    let stale_counter = mutations.clone();
    let rejected = super::guarded_commit(&stale)(Box::new(move || {
        stale_counter.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }));
    assert!(rejected.is_err());
    let current_counter = mutations.clone();
    super::guarded_commit(&current)(Box::new(move || {
        current_counter.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }))
    .unwrap();
    assert_eq!(mutations.load(Ordering::SeqCst), 1);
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
async fn explicit_observation_reports_missing_session_with_route_identity() {
    let directory = tempfile::tempdir().unwrap();
    let observation =
        observe_oauth_profile_credentials(directory.path(), AuthProvider::OpenAi, "route-a").await;

    assert_eq!(observation.route_id, "route-a");
    assert_eq!(observation.provider, AuthProvider::OpenAi);
    assert!(observation.observed_at_unix_seconds > 0);
    assert_eq!(
        observation.state,
        OAuthCredentialObservationState::NoSavedSession
    );
}

#[tokio::test]
async fn cancelling_logout_waiter_does_not_skip_metadata_cleanup() {
    let directory = tempfile::tempdir().unwrap();
    let reference = CredentialRef::from("logout-cancellation-reference");
    set_credential(
        directory.path(),
        AuthProvider::Anthropic,
        "route-a",
        &reference,
        None,
    )
    .unwrap();

    let (started_tx, started_rx) = tokio::sync::oneshot::channel();
    let (finish_tx, finish_rx) = tokio::sync::oneshot::channel();
    let task = spawn_logout_operation(
        directory.path().to_owned(),
        AuthProvider::Anthropic,
        "route-a".to_owned(),
        move |actual_reference, _commit| async move {
            assert_eq!(actual_reference, reference);
            let _test_result = started_tx.send(());
            let _test_result = finish_rx.await;
            Ok(())
        },
    );

    started_rx.await.unwrap();
    drop(task);
    let _test_result = finish_tx.send(());

    tokio::time::timeout(std::time::Duration::from_secs(2), async {
        loop {
            if credential_for_async(directory.path(), AuthProvider::Anthropic, "route-a")
                .await
                .unwrap()
                .is_none()
            {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("detached logout should remove the local metadata mapping");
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
fn expired_access_token_does_not_claim_session_or_refresh_is_unusable() {
    assert_eq!(
        session_state(9, 10),
        OAuthCredentialObservationState::SavedSession {
            access_token_expires_at_unix_seconds: 9,
            access_token_expired: true,
        }
    );
    assert_eq!(
        session_state(11, 10),
        OAuthCredentialObservationState::SavedSession {
            access_token_expires_at_unix_seconds: 11,
            access_token_expired: false,
        }
    );
}

#[test]
fn credential_lookup_failures_keep_safe_distinctions() {
    assert_eq!(
        classify_lookup_error(true),
        OAuthCredentialObservationState::LookupUnavailable {
            reason: CredentialLookupUnavailable::KeychainAccessDenied,
        }
    );
    assert_eq!(
        classify_lookup_error(false),
        OAuthCredentialObservationState::LookupUnavailable {
            reason: CredentialLookupUnavailable::CredentialStateUnavailable,
        }
    );
    assert_eq!(
        classify_auth_error(&AuthError::InvalidMetadata),
        OAuthCredentialObservationState::Uninspectable {
            reason: CredentialUninspectable::InvalidRouteMetadata,
        }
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
fn metadata_written_with_a_revision_still_keeps_its_sign_in() {
    let directory = tempfile::tempdir().unwrap();
    std::fs::write(
        directory.path().join("provider-auth.json"),
        r#"{"version":1,"revision":7,"profiles":{"route-a":{"provider":"openai","credential_ref":"kept"}}}"#,
    )
    .unwrap();
    assert_eq!(
        route_credential_reference(directory.path(), AuthProvider::OpenAi, "route-a")
            .unwrap()
            .unwrap()
            .as_str(),
        "kept"
    );
}

#[test]
fn missing_metadata_is_empty_and_unknown_versions_are_rejected() {
    let directory = tempfile::tempdir().unwrap();
    assert!(read_metadata(directory.path()).unwrap().profiles.is_empty());
    std::fs::write(
        directory.path().join("provider-auth.json"),
        r#"{"version":9,"profiles":{}}"#,
    )
    .unwrap();
    assert!(matches!(
        read_metadata(directory.path()),
        Err(AuthError::InvalidMetadata)
    ));
}

#[test]
fn malformed_auth_metadata_retains_parse_cause_without_changing_message() {
    use std::error::Error as _;

    let directory = tempfile::tempdir().unwrap();
    std::fs::write(directory.path().join("provider-auth.json"), b"not json").unwrap();

    let Err(error) = read_metadata(directory.path()) else {
        panic!("malformed auth metadata should be rejected");
    };
    assert_eq!(
        error.to_string(),
        "provider authentication metadata is invalid"
    );
    assert!(
        error
            .source()
            .is_some_and(|source| { source.downcast_ref::<serde_json::Error>().is_some() })
    );
}

#[test]
fn auth_metadata_io_retains_cause_without_changing_message() {
    use std::error::Error as _;

    let directory = tempfile::tempdir().unwrap();
    let not_a_directory = directory.path().join("file");
    std::fs::write(&not_a_directory, b"file").unwrap();

    let Err(error) = read_metadata(&not_a_directory) else {
        panic!("a file used as the data directory should fail");
    };
    assert_eq!(
        error.to_string(),
        "could not update provider authentication metadata"
    );
    assert!(
        error
            .source()
            .is_some_and(|source| source.downcast_ref::<std::io::Error>().is_some())
    );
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

#[tokio::test]
async fn async_auth_metadata_round_trips_local_opaque_reference() {
    let directory = tempfile::tempdir().unwrap();
    let reference = CredentialRef::from("local-opaque-ref");

    let receipt = super::begin_auth_receipt(directory.path(), "route-local").unwrap();
    set_credential_async(
        directory.path(),
        AuthProvider::OpenAi,
        "route-local",
        &reference,
        &receipt,
    )
    .await
    .unwrap();
    assert_eq!(
        credential_for_async(directory.path(), AuthProvider::OpenAi, "route-local")
            .await
            .unwrap()
            .unwrap()
            .as_str(),
        "local-opaque-ref"
    );
    let receipt = super::begin_auth_receipt(directory.path(), "route-local").unwrap();
    remove_credential(directory.path(), "route-local", &receipt).unwrap();
    assert!(
        credential_for_async(directory.path(), AuthProvider::OpenAi, "route-local")
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn failed_auth_metadata_binding_preserves_error_and_data() {
    use std::error::Error as _;

    let directory = tempfile::tempdir().unwrap();
    let metadata = directory.path().join("provider-auth.json");
    fs::write(&metadata, b"invalid metadata").unwrap();
    let reference = CredentialRef::from("private-synthetic-reference");

    let receipt = super::begin_auth_receipt(directory.path(), "route-local").unwrap();
    let error = set_credential_async(
        directory.path(),
        AuthProvider::OpenAi,
        "route-local",
        &reference,
        &receipt,
    )
    .await
    .unwrap_err();
    assert!(matches!(error, AuthError::InvalidMetadataJson(_)));
    assert_eq!(
        error.to_string(),
        "provider authentication metadata is invalid"
    );
    assert!(!error.to_string().contains(reference.as_str()));
    assert!(!format!("{error:?}").contains(reference.as_str()));
    assert!(error.source().is_some());
    assert_eq!(fs::read(metadata).unwrap(), b"invalid metadata");
}

#[tokio::test]
async fn auth_worker_panic_retains_join_source_and_sanitized_text() {
    use std::error::Error as _;

    let error = metadata_worker::<(), _>(|| panic!("worker detail must remain internal"))
        .await
        .unwrap_err();
    assert_eq!(
        error.to_string(),
        "could not update provider authentication metadata"
    );
    assert!(
        error
            .source()
            .is_some_and(|source| source.downcast_ref::<tokio::task::JoinError>().is_some())
    );
}

#[tokio::test]
async fn browser_worker_uses_injected_local_launcher_and_sanitizes_failure() {
    open_browser_with("https://example.invalid".to_owned(), |url| {
        assert_eq!(url, "https://example.invalid");
        Ok(true)
    })
    .await
    .unwrap();

    let trace_bytes = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::WARN)
        .with_ansi(false)
        .without_time()
        .with_writer(TraceBuffer(trace_bytes.clone()))
        .finish();
    let default_subscriber = tracing::subscriber::set_default(subscriber);
    let error = open_browser_with("ignored".to_owned(), |_| {
        Err(std::io::Error::other("local launcher detail"))
    })
    .await
    .unwrap_err();
    drop(default_subscriber);

    assert_eq!(error.to_string(), "could not open the system browser");
    let diagnostics = String::from_utf8(trace_bytes.lock().unwrap().clone()).unwrap();
    assert!(diagnostics.contains("stage=\"browser\""));
    assert!(diagnostics.contains("error_class=\"browser_open_failed\""));
    assert!(!diagnostics.contains("local launcher detail"));
    assert!(!diagnostics.contains("ignored"));
    assert!(!diagnostics.contains("example.invalid"));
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
    let keychain_error = super::OAuthError::KeychainDeniedCause(std::sync::Arc::new(
        std::io::Error::other("private platform detail"),
    ));
    let no_default_keychain_error = super::OAuthError::NoDefaultKeychainCause(std::sync::Arc::new(
        std::io::Error::other("private default-keychain detail"),
    ));
    let other_error = super::OAuthError::OtherCause(std::sync::Arc::new(std::io::Error::other(
        "private provider detail",
    )));

    let errors = tracing::subscriber::with_default(subscriber, || {
        let manager = super::provider_auth_failure("manager", &keychain_error);
        let keychain_read =
            super::provider_auth_failure("keychain_read", &no_default_keychain_error);
        let begin = super::provider_auth_failure("begin", &other_error);
        let complete = super::provider_auth_failure("complete", &super::OAuthError::Other);
        super::log_auth_failure("metadata", "read_failed");
        super::log_auth_failure("metadata", "write_failed");
        (manager, keychain_read, begin, complete)
    });

    assert_eq!(
        errors.0.to_string(),
        "provider authentication failed; check Keychain access and try again"
    );
    assert_eq!(
        errors.1.to_string(),
        "No default Keychain is available. Set a default Keychain in Keychain Access, then try again."
    );
    assert_eq!(errors.2.to_string(), errors.0.to_string());
    assert_eq!(errors.3.to_string(), errors.0.to_string());
    let diagnostics = String::from_utf8(trace_bytes.lock().unwrap().clone()).unwrap();
    assert!(diagnostics.contains("stage=\"manager\""));
    assert!(diagnostics.contains("stage=\"keychain_read\""));
    assert!(diagnostics.contains("stage=\"begin\""));
    assert!(diagnostics.contains("stage=\"complete\""));
    assert!(diagnostics.contains("stage=\"metadata\""));
    assert!(diagnostics.contains("error_class=\"keychain_access_denied\""));
    assert!(diagnostics.contains("error_class=\"no_default_keychain\""));
    assert!(diagnostics.contains("error_class=\"other\""));
    assert!(diagnostics.contains("error_class=\"read_failed\""));
    assert!(diagnostics.contains("error_class=\"write_failed\""));
    assert!(!diagnostics.contains("private platform detail"));
    assert!(!diagnostics.contains("private default-keychain detail"));
    assert!(!diagnostics.contains("private provider detail"));
}

#[tokio::test]
async fn login_metadata_read_failure_logs_only_fixed_stage_and_class() {
    let directory = tempfile::tempdir().unwrap();
    fs::write(directory.path().join("provider-auth.json"), b"not json").unwrap();
    let trace_bytes = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::WARN)
        .with_ansi(false)
        .without_time()
        .with_writer(TraceBuffer(trace_bytes.clone()))
        .finish();
    let default_subscriber = tracing::subscriber::set_default(subscriber);
    let error = super::login(directory.path(), AuthProvider::OpenAi, "route-a")
        .await
        .unwrap_err();
    drop(default_subscriber);

    assert_eq!(
        error.to_string(),
        "provider authentication metadata is invalid"
    );
    let diagnostics = String::from_utf8(trace_bytes.lock().unwrap().clone()).unwrap();
    assert!(diagnostics.contains("stage=\"metadata\""));
    assert!(diagnostics.contains("error_class=\"read_failed\""));
    assert!(!diagnostics.contains("not json"));
    assert!(!diagnostics.contains("route-a"));
}
