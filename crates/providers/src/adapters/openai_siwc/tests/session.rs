use super::*;
use crate::{
    Provider, ProviderError, ProviderId, ProviderRequest, Route, RouteId, adapters::OpenAiAdapter,
};
use tokio_util::sync::CancellationToken;

#[tokio::test]
async fn missing_profile_is_distinct_from_invalid() {
    let store = memory_store();
    let sessions = manager(
        store.clone(),
        Url::parse("http://127.0.0.1:1/token").expect("unused token endpoint"),
    );
    let adapter = OpenAiAdapter::with_siwc_and_timeouts(
        ProviderId::from("openai"),
        Arc::new(sessions.sessions.clone()),
        std::time::Duration::from_secs(1),
        None,
    );
    let request = |reference| {
        let route = Route::new(
            RouteId::from("fixture"),
            ProviderId::from("openai"),
            "https://api.openai.com/v1",
            "fixture-model",
            Some(reference),
        );
        ProviderRequest::new(route, Vec::new(), Vec::new(), Some(1))
    };
    let missing = CredentialRef::from("missing-test-profile");
    let result = adapter
        .stream(request(missing), CancellationToken::new())
        .await;
    assert!(matches!(result, Err(ProviderError::MissingOAuthProfile)));
    let invalid = CredentialRef::from("invalid-test-profile");
    store
        .file
        .save(&profile_account(&invalid), &"not-json")
        .unwrap();
    let Err(error) = adapter
        .stream(request(invalid), CancellationToken::new())
        .await
    else {
        panic!("invalid profile must not dispatch");
    };
    assert!(matches!(
        error,
        ProviderError::Caused {
            kind: crate::FailureKind::Authentication,
            ..
        }
    ));
}

#[tokio::test]
async fn subscription_model_discovery_requires_a_saved_session() {
    let store = memory_store();
    let sessions = manager(
        store,
        Url::parse("http://127.0.0.1:1/token").expect("unused token endpoint"),
    );
    let adapter = OpenAiAdapter::with_siwc_and_timeouts(
        ProviderId::from("openai"),
        Arc::new(sessions.sessions.clone()),
        std::time::Duration::from_secs(1),
        None,
    );
    let route = Route::new(
        RouteId::from("fixture"),
        ProviderId::from("openai"),
        "https://api.openai.com/v1",
        "fixture-model",
        Some(CredentialRef::from("missing-profile")),
    );
    let result = adapter.list_models(&route, CancellationToken::new()).await;
    assert!(matches!(result, Err(ProviderError::MissingOAuthProfile)));
}

#[tokio::test]
async fn refresh_persists_new_access_token_and_retains_omitted_refresh_token() {
    let listener = TcpListener::bind(("127.0.0.1", 0))
        .await
        .expect("bind token fixture");
    let endpoint = Url::parse(&format!(
        "http://{}/token",
        listener.local_addr().expect("address")
    ))
    .expect("token URL");
    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.expect("accept refresh");
        let request = read_http_request(&mut stream).await;
        let response =
            r#"{"access_token":"new-access-test","token_type":"Bearer","expires_in":3600}"#;
        let wire = format!(
            "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{response}",
            response.len()
        );
        stream
            .write_all(wire.as_bytes())
            .await
            .expect("write refresh response");
        request
    });
    let store = memory_store();
    let reference = CredentialRef::from(CLIENT_ID);
    store
        .save_profile(&reference, &stored_profile(1))
        .expect("save expired profile");
    let sessions = manager(store.clone(), endpoint);

    let token = sessions.valid_access_token(&reference).await.unwrap();
    let token = token.unwrap();
    assert_eq!(token.0.expose(), "new-access-test");
    let request = server.await.expect("refresh fixture task");
    let request = String::from_utf8_lossy(&request);
    let form = request.split_once("\r\n\r\n").expect("refresh form body").1;
    let fields = url::form_urlencoded::parse(form.as_bytes()).collect::<HashMap<_, _>>();
    assert_eq!(
        fields.get("grant_type").map(AsRef::as_ref),
        Some("refresh_token")
    );
    assert_eq!(fields.get("client_id").map(AsRef::as_ref), Some(CLIENT_ID));
    assert_eq!(
        fields.get("refresh_token").map(AsRef::as_ref),
        Some("old-refresh-test")
    );
    assert!(!fields.contains_key("resource"));
    assert!(!fields.contains_key("scope"));

    let refreshed = store
        .load_profile(&reference)
        .expect("load refreshed profile")
        .expect("profile remains stored");
    assert_eq!(refreshed.access_token, "new-access-test");
    assert_eq!(refreshed.refresh_token, "old-refresh-test");
    assert!(refreshed.expires_at > unix_now());
}

#[tokio::test]
async fn subscription_catalog_preserves_refresh_denial_status_without_secrets() {
    for status in [401, 403] {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let endpoint =
            Url::parse(&format!("http://{}/token", listener.local_addr().unwrap())).unwrap();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            read_http_request(&mut stream).await;
            stream
                .write_all(
                    format!(
                        "HTTP/1.1 {status} Denied\r\ncontent-length: 0\r\nconnection: close\r\n\r\n"
                    )
                    .as_bytes(),
                )
                .await
                .unwrap();
        });
        let store = memory_store();
        let reference = CredentialRef::from("synthetic-refusal");
        store.save_profile(&reference, &stored_profile(1)).unwrap();
        let sessions = manager(store, endpoint);
        let adapter = OpenAiAdapter::with_siwc_and_timeouts(
            ProviderId::from("openai"),
            Arc::new(sessions.sessions.clone()),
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
        server.await.unwrap();
    }
}

#[tokio::test]
async fn invalid_refresh_responses_do_not_replace_the_stored_session() {
    for response in [
        r#"{"access_token":" ","token_type":"Bearer","expires_in":3600}"#,
        r#"{"access_token":"new-access-test","token_type":"Bearer","expires_in":0}"#,
    ] {
        let listener = TcpListener::bind(("127.0.0.1", 0))
            .await
            .expect("bind token fixture");
        let endpoint = Url::parse(&format!(
            "http://{}/token",
            listener.local_addr().expect("address")
        ))
        .expect("token URL");
        let response = response.to_owned();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.expect("accept refresh");
            let _request = read_http_request(&mut stream).await;
            let wire = format!(
                "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{response}",
                response.len()
            );
            stream
                .write_all(wire.as_bytes())
                .await
                .expect("write refresh response");
        });
        let store = memory_store();
        let reference = CredentialRef::from(CLIENT_ID);
        store
            .save_profile(&reference, &stored_profile(1))
            .expect("save expired profile");
        let sessions = manager(store.clone(), endpoint);

        assert!(sessions.valid_access_token(&reference).await.is_err());
        server.await.expect("refresh fixture task");
        let unchanged = store
            .load_profile(&reference)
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
    store.save_profile(&reference, &profile).unwrap();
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
            .load_profile(&reference)
            .unwrap()
            .unwrap()
            .refresh_token,
        profile.refresh_token
    );
}

#[tokio::test]
async fn sign_out_clears_tokens_but_retains_the_issued_registration_for_reauthentication() {
    let _port_lock = sign_in_port_lock().await;
    let listener = TcpListener::bind(("127.0.0.1", 0))
        .await
        .expect("bind discovery fixture");
    let endpoint = Url::parse(&format!(
        "http://{}/discovery",
        listener.local_addr().expect("discovery address")
    ))
    .expect("discovery URL");
    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.expect("accept discovery");
        let _request = read_http_request(&mut stream).await;
        stream
            .write_all(
                b"HTTP/1.1 500 Unavailable\r\ncontent-length: 0\r\nconnection: close\r\n\r\n",
            )
            .await
            .expect("write failed discovery response");
    });
    let store = memory_store();
    let reference = CredentialRef::from(CLIENT_ID);
    store
        .save_profile(&reference, &stored_profile(unix_now() + 3600))
        .expect("save signed-in profile");
    let sessions = manager_with_discovery(
        store.clone(),
        Url::parse("http://127.0.0.1:1/token").expect("token endpoint"),
        endpoint,
    );

    assert_eq!(
        sessions.sign_out(&reference, None).await.expect("sign out"),
        RevocationOutcome::NotConfirmed
    );
    server.await.expect("discovery fixture task");
    let retained = store
        .load_profile(&reference)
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
    assert_eq!(
        attempt
            .listener
            .local_addr()
            .expect("callback address")
            .port(),
        1455
    );
    let query = attempt
        .authorization_url()
        .query_pairs()
        .map(|(key, value)| (key.into_owned(), value.into_owned()))
        .collect::<HashMap<_, _>>();
    assert_eq!(query.get("client_id").map(AsRef::as_ref), Some(CLIENT_ID));
    assert!(!query.contains_key("id_token_hint"));
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "One integration scenario verifies the sign-out race across exchange, validation, and token persistence."
)]
async fn sign_out_during_code_exchange_prevents_late_token_persistence() {
    let _port_lock = sign_in_port_lock().await;
    let token_listener = TcpListener::bind(("127.0.0.1", 0))
        .await
        .expect("bind token fixture");
    let token_endpoint = Url::parse(&format!(
        "http://{}/token",
        token_listener.local_addr().expect("token address")
    ))
    .expect("token endpoint");
    let jwks_listener = TcpListener::bind(("127.0.0.1", 0))
        .await
        .expect("bind JWKS fixture");
    let jwks_endpoint = Url::parse(&format!(
        "http://{}/jwks",
        jwks_listener.local_addr().expect("JWKS address")
    ))
    .expect("JWKS endpoint");
    let discovery_listener = TcpListener::bind(("127.0.0.1", 0))
        .await
        .expect("bind discovery fixture");
    let discovery_endpoint = Url::parse(&format!(
        "http://{}/discovery",
        discovery_listener.local_addr().expect("discovery address")
    ))
    .expect("discovery endpoint");

    let store = memory_store();
    let reference = CredentialRef::from(CLIENT_ID);
    store
        .save_profile(&reference, &stored_profile(unix_now() + 3600))
        .expect("save existing registration");
    let sessions = manager_with_jwks(
        store.clone(),
        token_endpoint,
        discovery_endpoint,
        jwks_endpoint,
    );
    let attempt = sessions
        .begin_sign_in(Some(reference.clone()))
        .await
        .expect("begin reauthorization");
    let state = attempt.state.clone();
    let callback_address = attempt.listener.local_addr().expect("callback address");
    assert_eq!(callback_address.port(), 1455);
    let id_token = signed_id_token(
        &attempt.nonce,
        CLIENT_ID,
        ISSUER,
        unix_now() + 3600,
        "subject-test",
        jsonwebtoken::Algorithm::RS256,
        "test-kid",
    );
    let response = json!({
        "access_token": "late-access-token",
        "refresh_token": "late-refresh-token",
        "id_token": id_token,
        "token_type": "Bearer",
        "expires_in": 3600
    })
    .to_string();
    let (exchange_started_tx, exchange_started_rx) = tokio::sync::oneshot::channel();
    let (release_exchange_tx, release_exchange_rx) = tokio::sync::oneshot::channel();
    let token_server = tokio::spawn(async move {
        let (mut stream, _) = token_listener.accept().await.expect("accept code exchange");
        let _request = read_http_request(&mut stream).await;
        let _test_result = exchange_started_tx.send(());
        let _test_result = release_exchange_rx.await;
        let wire = format!(
            "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{response}",
            response.len()
        );
        stream
            .write_all(wire.as_bytes())
            .await
            .expect("write code-exchange response");
    });
    let jwks_server = tokio::spawn(serve_jwks(jwks_listener, 1));
    let discovery_server = tokio::spawn(async move {
        let (mut stream, _) = discovery_listener
            .accept()
            .await
            .expect("accept discovery request");
        let _request = read_http_request(&mut stream).await;
        stream
            .write_all(
                b"HTTP/1.1 500 Unavailable\r\ncontent-length: 0\r\nconnection: close\r\n\r\n",
            )
            .await
            .expect("write unavailable discovery response");
    });
    let complete = {
        let sessions = sessions.clone();
        tokio::spawn(async move { sessions.complete_sign_in(attempt, None).await })
    };
    send_callback(callback_address, &state, Some(CLIENT_ID)).await;
    exchange_started_rx.await.expect("code exchange started");

    assert_eq!(
        sessions.sign_out(&reference, None).await.expect("sign out"),
        RevocationOutcome::NotConfirmed
    );
    discovery_server.await.expect("discovery fixture task");
    release_exchange_tx.send(()).expect("release code exchange");
    assert!(complete.await.expect("complete-sign-in task").is_err());
    token_server.await.expect("token fixture task");
    jwks_server.await.expect("JWKS fixture task");

    let after_sign_out = store
        .load_profile(&reference)
        .expect("load profile after sign-out")
        .expect("registration remains stored");
    assert_eq!(after_sign_out.access_token, "");
    assert_eq!(after_sign_out.refresh_token, "");
    assert_eq!(after_sign_out.client_id, CLIENT_ID);
}
