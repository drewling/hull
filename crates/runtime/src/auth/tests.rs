use super::{
    AuthCommand, AuthError, AuthProvider, CredentialLookupUnavailable, CredentialUninspectable,
    OAuthCredentialObservationState, OAuthProfileCredentialObservation, classify_auth_error,
    classify_lookup_error, credential_for_async, credential_reference_configured, metadata_worker,
    observe_oauth_profile_credentials, open_browser_with, parse_args, read_metadata,
    remove_credential_async, route_credential_reference, session_state, set_credential,
    set_credential_async, set_credential_if_unchanged, spawn_logout_operation,
};
use hull_providers::CredentialRef;
use std::fs;

#[tokio::test]
async fn route_retry_selects_saved_profile_without_repeating_sign_in() {
    let directory = tempfile::tempdir().unwrap();
    let data_dir = directory.path().join("data");
    fs::create_dir_all(&data_dir).unwrap();
    crate::initialize_host_provider_routes(&data_dir).unwrap();
    assert_eq!(
        crate::load_host_provider_routes(&data_dir)
            .unwrap()
            .default_route,
        Some(crate::RouteId::from("openai_siwc"))
    );

    let route_id = crate::RouteId::from("anthropic_subscription_oauth");
    set_credential(
        &data_dir,
        AuthProvider::Anthropic,
        route_id.as_str(),
        &CredentialRef::from("synthetic-route-retry-reference"),
    )
    .unwrap();

    let runtime = crate::Runtime::new_with_tools(
        crate::Store::open(directory.path().join("store.sqlite")).unwrap(),
        directory.path().join("artifacts"),
        Vec::new(),
        Vec::new(),
        Vec::new(),
    )
    .unwrap();

    let settings = runtime.retry_provider_routes(&data_dir, &route_id).unwrap();
    assert_eq!(settings.default_route, Some(route_id));

    runtime.shutdown(crate::ShutdownMode::Drain).await.unwrap();
}

#[test]
fn auth_parser_explains_usage_and_missing_provider() {
    let usage = parse_args(&["auth".into()]).unwrap_err();
    assert_eq!(
        usage.to_string(),
        "Usage: hull auth login PROVIDER [--route ID] | auth logout PROVIDER [--route ID] | auth status [--check]"
    );
    assert!(crate::cli::is_usage_error(&usage.to_string()));

    let missing = parse_args(&["auth".into(), "login".into()]).unwrap_err();
    assert_eq!(
        missing.to_string(),
        "missing provider for `hull auth login`; choose `openai` or `anthropic`"
    );
    assert!(crate::cli::is_usage_error(&missing.to_string()));

    let missing_logout = parse_args(&["auth".into(), "logout".into()]).unwrap_err();
    assert_eq!(
        missing_logout.to_string(),
        "missing provider for `hull auth logout`; choose `openai` or `anthropic`"
    );

    let unsupported = parse_args(&["auth".into(), "login".into(), "unknown".into()]).unwrap_err();
    assert_eq!(
        unsupported.to_string(),
        "unsupported provider 'unknown'; choose 'openai' or 'anthropic'"
    );
    assert!(!crate::cli::is_usage_error(&unsupported.to_string()));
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
    )
    .unwrap();

    let (started_tx, started_rx) = tokio::sync::oneshot::channel();
    let (finish_tx, finish_rx) = tokio::sync::oneshot::channel();
    let task = spawn_logout_operation(
        directory.path().to_owned(),
        AuthProvider::Anthropic,
        "route-a".to_owned(),
        move |actual_reference| async move {
            assert_eq!(actual_reference, reference);
            let _ = started_tx.send(());
            let _ = finish_rx.await;
            Ok(())
        },
    );

    started_rx.await.unwrap();
    drop(task);
    let _ = finish_tx.send(());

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
    )
    .unwrap();

    let result = spawn_logout_operation(
        directory.path().to_owned(),
        AuthProvider::Anthropic,
        "route-a".to_owned(),
        |_| async { Err(AuthError::Provider) },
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
    )
    .unwrap();

    let result = spawn_logout_operation(
        directory.path().to_owned(),
        AuthProvider::OpenAi,
        "route-a".to_owned(),
        |_| async { Err(AuthError::RevocationUnconfirmed) },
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
fn auth_command_parser_handles_login_status_logout_and_route_selection() {
    assert_eq!(
        parse_args(&["auth".into(), "login".into(), "openai".into()]).unwrap(),
        AuthCommand::Login {
            provider: AuthProvider::OpenAi,
            route: None,
            import_claude_code: false,
        }
    );
    assert_eq!(
        parse_args(&[
            "auth".into(),
            "login".into(),
            "anthropic".into(),
            "--route".into(),
            "claude-main".into(),
        ])
        .unwrap(),
        AuthCommand::Login {
            provider: AuthProvider::Anthropic,
            route: Some("claude-main".into()),
            import_claude_code: false,
        }
    );
    assert_eq!(
        parse_args(&[
            "auth".into(),
            "login".into(),
            "anthropic".into(),
            "--import-claude-code".into(),
        ])
        .unwrap(),
        AuthCommand::Login {
            provider: AuthProvider::Anthropic,
            route: None,
            import_claude_code: true,
        }
    );
    assert_eq!(
        parse_args(&["auth".into(), "status".into()]).unwrap(),
        AuthCommand::Status { check: false }
    );
    assert_eq!(
        parse_args(&["auth".into(), "status".into(), "--check".into()]).unwrap(),
        AuthCommand::Status { check: true }
    );
    assert!(parse_args(&["auth".into(), "login".into(), "unknown".into()]).is_err());
    assert!(parse_args(&["auth".into(), "status".into(), "openai".into()]).is_err());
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
fn stale_oauth_completion_cannot_replace_a_newer_route_reference() {
    let directory = tempfile::tempdir().unwrap();
    let first = CredentialRef::from("first-reference");
    let stale_completion = CredentialRef::from("stale-completion-reference");
    let other_profile = CredentialRef::from("other-profile-reference");
    set_credential(directory.path(), AuthProvider::OpenAi, "route-a", &first).unwrap();
    let expected_revision = read_metadata(directory.path()).unwrap().revision;
    // Rebinding the same opaque reference still advances metadata identity.
    set_credential(directory.path(), AuthProvider::OpenAi, "route-a", &first).unwrap();
    set_credential(
        directory.path(),
        AuthProvider::Anthropic,
        "route-b",
        &other_profile,
    )
    .unwrap();

    let result = set_credential_if_unchanged(
        directory.path(),
        AuthProvider::OpenAi,
        "route-a",
        Some(&first),
        expected_revision,
        &stale_completion,
    );

    assert!(matches!(result, Err(AuthError::CredentialChanged)));
    assert_eq!(
        route_credential_reference(directory.path(), AuthProvider::OpenAi, "route-a")
            .unwrap()
            .as_ref(),
        Some(&first)
    );
    assert_eq!(
        route_credential_reference(directory.path(), AuthProvider::Anthropic, "route-b")
            .unwrap()
            .as_ref(),
        Some(&other_profile)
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

#[tokio::test]
async fn async_auth_metadata_round_trips_local_opaque_reference() {
    let directory = tempfile::tempdir().unwrap();
    let reference = CredentialRef::from("local-opaque-ref");

    set_credential_async(
        directory.path(),
        AuthProvider::OpenAi,
        "route-local",
        &reference,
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
    let expected_revision = read_metadata(directory.path()).unwrap().revision;
    remove_credential_async(
        directory.path(),
        AuthProvider::OpenAi,
        "route-local",
        &reference,
        expected_revision,
    )
    .await
    .unwrap();
    assert!(
        credential_for_async(directory.path(), AuthProvider::OpenAi, "route-local")
            .await
            .unwrap()
            .is_none()
    );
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

    let error = open_browser_with("ignored".to_owned(), |_| {
        Err(std::io::Error::other("local launcher detail"))
    })
    .await
    .unwrap_err();
    assert_eq!(error.to_string(), "could not open the system browser");
}
