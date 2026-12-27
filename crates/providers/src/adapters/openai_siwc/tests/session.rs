use super::*;
use crate::{Provider, ProviderError, ProviderId, Route, RouteId, adapters::OpenAiAdapter};
use tokio_util::sync::CancellationToken;

#[tokio::test]
async fn refresh_persists_new_access_token_and_retains_omitted_refresh_token() {
    let response = r#"{"access_token":"new-access-test","token_type":"Bearer","expires_in":3600}"#;
    let (url, server) = endpoint(ok(response));
    let store = memory_store();
    let reference = CredentialRef::from(CLIENT_ID);
    store
        .save(&profile_account(&reference), &stored_profile(1))
        .expect("save expired profile");
    let sessions = manager(store.clone(), url);

    let token = sessions.valid_access_token(&reference).await.unwrap();
    assert_eq!(token.unwrap().0.expose(), "new-access-test");
    let fields = form(&server.join().expect("refresh fixture")[0]);
    let expected = [
        ("grant_type", "refresh_token"),
        ("client_id", CLIENT_ID),
        ("refresh_token", "old-refresh-test"),
    ];
    // Exactly these: no resource or scope.
    let expected = expected.map(|(key, value)| (key.to_owned(), value.to_owned()));
    assert_eq!(fields, HashMap::from(expected));

    let refreshed = store
        .load::<StoredProfile>(&profile_account(&reference))
        .expect("load refreshed profile")
        .expect("profile remains stored");
    assert_eq!(refreshed.access_token, "new-access-test");
    assert_eq!(refreshed.refresh_token, "old-refresh-test");
    assert!(refreshed.expires_at > unix_now());
}

#[tokio::test]
async fn subscription_catalog_preserves_refresh_denial_status_without_secrets() {
    for status in [401, 403] {
        let (url, server) = endpoint(reply(&format!("{status} Denied"), "", ""));
        let store = memory_store();
        let reference = CredentialRef::from("synthetic-refusal");
        store
            .save(&profile_account(&reference), &stored_profile(1))
            .unwrap();
        let sessions = manager(store, url);
        let adapter = OpenAiAdapter::with_siwc_and_timeouts(
            ProviderId::from("openai"),
            Arc::new(sessions),
            std::time::Duration::from_secs(1),
            None,
        );
        let route = Route::new(
            RouteId::from("fixture"),
            ProviderId::from("openai"),
            "https://api.openai.com/v1",
            "fixture-model",
            Some(reference),
        );
        let error = adapter
            .list_models(&route, CancellationToken::new())
            .await
            .unwrap_err();
        assert!(matches!(
            &error,
            ProviderError::HttpResponse { status: code, message: None, .. } if *code == status
        ));
        assert!(error.is_oauth_refresh_error());
        assert!(!format!("{error:?}").contains("old-refresh-test"));
        server.join().unwrap();
    }
}

#[tokio::test]
async fn invalid_refresh_responses_do_not_replace_the_stored_session() {
    for response in [
        r#"{"access_token":" ","token_type":"Bearer","expires_in":3600}"#,
        r#"{"access_token":"new-access-test","token_type":"Bearer","expires_in":0}"#,
    ] {
        let (url, server) = endpoint(ok(response));
        let store = memory_store();
        let reference = CredentialRef::from(CLIENT_ID);
        store
            .save(&profile_account(&reference), &stored_profile(1))
            .expect("save expired profile");
        let sessions = manager(store.clone(), url);

        assert!(sessions.valid_access_token(&reference).await.is_err());
        server.join().expect("refresh fixture");
        let unchanged = store
            .load::<StoredProfile>(&profile_account(&reference))
            .expect("load unchanged profile")
            .expect("profile remains stored");
        assert_eq!(unchanged.access_token, "old-access-test");
        assert_eq!(unchanged.refresh_token, "old-refresh-test");
    }
}

#[tokio::test]
async fn superseded_sign_out_cannot_clear_tokens_or_advance_profile() {
    let store = memory_store();
    let reference = CredentialRef::from(CLIENT_ID);
    let profile = stored_profile(unix_now() + 3600);
    store.save(&profile_account(&reference), &profile).unwrap();
    let sessions = manager_with_discovery(
        store.clone(),
        Url::parse("http://127.0.0.1:1/token").unwrap(),
        Url::parse("http://127.0.0.1:1/discovery").unwrap(),
    );
    let before = *profile_lock(&reference).lock().await;
    let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let observed = calls.clone();
    let reject: super::super::super::CredentialCommit = Arc::new(move |_| {
        observed.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Err(OAuthError::Other)
    });
    assert!(sessions.sign_out(&reference, Some(reject)).await.is_err());
    assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1);
    assert_eq!(*profile_lock(&reference).lock().await, before);
    assert_eq!(
        store
            .load::<StoredProfile>(&profile_account(&reference))
            .unwrap()
            .unwrap()
            .refresh_token,
        profile.refresh_token
    );
}

#[tokio::test]
async fn sign_out_clears_tokens_but_retains_the_issued_registration_for_reauthentication() {
    let _port_lock = sign_in_port_lock().await;
    let (url, server) = endpoint(unavailable());
    let store = memory_store();
    let reference = CredentialRef::from(CLIENT_ID);
    store
        .save(
            &profile_account(&reference),
            &stored_profile(unix_now() + 3600),
        )
        .expect("save signed-in profile");
    let sessions = manager_with_discovery(store.clone(), unused_endpoint(), url);

    assert_eq!(
        sessions.sign_out(&reference, None).await.expect("sign out"),
        RevocationOutcome::NotConfirmed
    );
    server.join().expect("discovery fixture");
    let retained = store
        .load::<StoredProfile>(&profile_account(&reference))
        .expect("load retained registration")
        .expect("registration remains stored");
    assert_eq!(retained.access_token, "");
    assert_eq!(retained.refresh_token, "");
    assert_eq!(retained.id_token, "");
    assert_eq!(retained.client_id, CLIENT_ID);

    let attempt = sessions
        .begin_sign_in(Some(reference))
        .await
        .expect("reauthorize retained registration");
    let query = query(&attempt);
    assert_eq!(query.get("client_id").map(AsRef::as_ref), Some(CLIENT_ID));
    assert!(!query.contains_key("id_token_hint"));
}

#[tokio::test]
async fn sign_out_during_code_exchange_prevents_late_token_persistence() {
    let _port_lock = sign_in_port_lock().await;
    let (token_listener, token_url) = bound().await;
    let (jwks_url, jwks_server) = endpoint(ok(&test_jwks_json()));
    let (discovery_url, discovery_server) = endpoint(unavailable());

    let store = memory_store();
    let reference = CredentialRef::from(CLIENT_ID);
    store
        .save(
            &profile_account(&reference),
            &stored_profile(unix_now() + 3600),
        )
        .expect("save existing registration");
    let sessions = manager_with_jwks(store.clone(), token_url, discovery_url, jwks_url);
    let attempt = sessions
        .begin_sign_in(Some(reference.clone()))
        .await
        .expect("begin reauthorization");
    let callback = format!(
        "state={}&code=authorization-code&client_id={CLIENT_ID}",
        attempt.state
    );
    let response = code_grant(
        &attempt.nonce,
        "subject-test",
        "late-access-token",
        "late-refresh-token",
    );
    let (started, exchange_started) = tokio::sync::oneshot::channel();
    let (release, released) = tokio::sync::oneshot::channel::<()>();
    let held = async move {
        let _sent = started.send(());
        let _released = released.await;
    };
    let token_server = answer(token_listener, held, ok(&response));
    let complete = {
        let sessions = sessions.clone();
        tokio::spawn(async move { sessions.complete_sign_in(attempt, None).await })
    };
    redirect(1455, "localhost", &callback).await;
    exchange_started.await.expect("code exchange started");

    assert_eq!(
        sessions.sign_out(&reference, None).await.expect("sign out"),
        RevocationOutcome::NotConfirmed
    );
    discovery_server.join().expect("discovery fixture");
    release.send(()).expect("release code exchange");
    assert!(complete.await.expect("complete-sign-in task").is_err());
    token_server.await.expect("token fixture task");
    jwks_server.join().expect("JWKS fixture");

    let after_sign_out = store
        .load::<StoredProfile>(&profile_account(&reference))
        .expect("load profile after sign-out")
        .expect("registration remains stored");
    assert_eq!(after_sign_out.access_token, "");
    assert_eq!(after_sign_out.refresh_token, "");
    assert_eq!(after_sign_out.client_id, CLIENT_ID);
}
