use super::*;

#[tokio::test]
async fn cached_access_token_is_not_returned_without_direct_use_grants() {
    let backend: Arc<CredentialStore> = mock::Store::new().expect("create in-memory store");
    let store = KeychainOpenAiSiwcStore::with_store(Arc::clone(&backend));
    let reference = CredentialRef::from("oaiapp_hull-test");
    store
        .save_profile(
            &reference,
            &stored_profile(&["resource.invoke"], unix_now() + 3600),
        )
        .expect("save profile fixture");
    let sessions = manager(
        KeychainOpenAiSiwcStore::with_store(backend),
        Url::parse("http://127.0.0.1:1/token").expect("token fixture URL"),
    );

    assert!(sessions.valid_access_token(&reference).await.is_err());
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
    let backend: Arc<CredentialStore> = mock::Store::new().expect("create in-memory store");
    let store = KeychainOpenAiSiwcStore::with_store(Arc::clone(&backend));
    let reference = CredentialRef::from("oaiapp_hull-test");
    store
        .save_profile(&reference, &stored_profile(&required_scopes(), 1))
        .expect("save expired profile");
    let sessions = manager(store.clone(), endpoint);

    let token = sessions
        .valid_access_token(&reference)
        .await
        .expect("refresh access token");
    assert_eq!(token.expose(), "new-access-test");
    let request = server.await.expect("refresh fixture task");
    let request = String::from_utf8_lossy(&request);
    let form = request.split_once("\r\n\r\n").expect("refresh form body").1;
    let fields = url::form_urlencoded::parse(form.as_bytes()).collect::<HashMap<_, _>>();
    assert_eq!(
        fields.get("grant_type").map(AsRef::as_ref),
        Some("refresh_token")
    );
    assert_eq!(
        fields.get("client_id").map(AsRef::as_ref),
        Some("oaiapp_hull-test")
    );
    assert_eq!(
        fields.get("refresh_token").map(AsRef::as_ref),
        Some("old-refresh-test")
    );
    assert_eq!(fields.get("resource").map(AsRef::as_ref), Some(RESOURCE));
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
async fn invalid_refresh_token_fields_do_not_replace_the_stored_session() {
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
        let backend: Arc<CredentialStore> = mock::Store::new().expect("create in-memory store");
        let store = KeychainOpenAiSiwcStore::with_store(backend);
        let reference = CredentialRef::from("oaiapp_hull-test");
        store
            .save_profile(&reference, &stored_profile(&required_scopes(), 1))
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
async fn sign_out_clears_tokens_but_retains_the_issued_registration_for_reauthentication() {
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
    let backend: Arc<CredentialStore> = mock::Store::new().expect("create in-memory store");
    let store = KeychainOpenAiSiwcStore::with_store(Arc::clone(&backend));
    let reference = CredentialRef::from("oaiapp_signout-retain-test");
    store
        .save_profile(
            &reference,
            &stored_profile_for(
                "oaiapp_signout-retain-test",
                &required_scopes(),
                unix_now() + 3600,
            ),
        )
        .expect("save signed-in profile");
    let sessions = manager_with_discovery(
        store.clone(),
        Url::parse("http://127.0.0.1:1/token").expect("token endpoint"),
        endpoint,
    );

    assert_eq!(
        sessions.sign_out(&reference).await.expect("sign out"),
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
    assert_eq!(retained.client_id, "oaiapp_signout-retain-test");
    assert_eq!(retained.host_id, "hull-host-test");

    let attempt = sessions
        .begin_sign_in(Some(reference))
        .await
        .expect("reauthorize retained registration");
    let query = attempt
        .authorization_url()
        .query_pairs()
        .map(|(key, value)| (key.into_owned(), value.into_owned()))
        .collect::<HashMap<_, _>>();
    assert_eq!(
        query.get("client_id").map(AsRef::as_ref),
        Some("oaiapp_signout-retain-test")
    );
    assert!(!query.contains_key("id_token_hint"));
}

#[tokio::test]
async fn sign_out_invalidates_an_already_started_sign_in_attempt() {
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
    let backend: Arc<CredentialStore> = mock::Store::new().expect("create in-memory store");
    let store = KeychainOpenAiSiwcStore::with_store(Arc::clone(&backend));
    let reference = CredentialRef::from("oaiapp_signout-pending-test");
    store
        .save_profile(
            &reference,
            &stored_profile_for(
                "oaiapp_signout-pending-test",
                &required_scopes(),
                unix_now() + 3600,
            ),
        )
        .expect("save signed-in profile");
    let sessions = manager_with_discovery(
        store,
        Url::parse("http://127.0.0.1:1/token").expect("token endpoint"),
        endpoint,
    );
    let attempt = sessions
        .begin_sign_in(Some(reference.clone()))
        .await
        .expect("begin reauthorization");

    sessions.sign_out(&reference).await.expect("sign out");
    server.await.expect("discovery fixture task");
    assert!(sessions.complete_sign_in(attempt).await.is_err());
}

#[tokio::test]
#[allow(
    clippy::too_many_lines,
    reason = "One integration scenario verifies the sign-out race across exchange, validation, and token persistence."
)]
async fn sign_out_during_code_exchange_prevents_late_token_persistence() {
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

    let backend: Arc<CredentialStore> = mock::Store::new().expect("create in-memory store");
    let store = KeychainOpenAiSiwcStore::with_store(Arc::clone(&backend));
    let reference = CredentialRef::from("oaiapp_signout-race-test");
    store
        .save_profile(
            &reference,
            &stored_profile_for(
                "oaiapp_signout-race-test",
                &required_scopes(),
                unix_now() + 3600,
            ),
        )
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
    let id_token = signed_id_token(
        &attempt.nonce,
        "oaiapp_signout-race-test",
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
        "expires_in": 3600,
        "scope": "openid profile email offline_access resource.invoke chatgpt.tokens.use.direct"
    })
    .to_string();
    let (exchange_started_tx, exchange_started_rx) = tokio::sync::oneshot::channel();
    let (release_exchange_tx, release_exchange_rx) = tokio::sync::oneshot::channel();
    let token_server = tokio::spawn(async move {
        let (mut stream, _) = token_listener.accept().await.expect("accept code exchange");
        let _request = read_http_request(&mut stream).await;
        let _ = exchange_started_tx.send(());
        let _ = release_exchange_rx.await;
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
        tokio::spawn(async move { sessions.complete_sign_in(attempt).await })
    };
    send_callback(callback_address, &state, Some("oaiapp_signout-race-test")).await;
    exchange_started_rx.await.expect("code exchange started");

    assert_eq!(
        sessions.sign_out(&reference).await.expect("sign out"),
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
    assert_eq!(after_sign_out.client_id, "oaiapp_signout-race-test");
}

#[tokio::test]
async fn refresh_waiter_uses_keychain_profile_rotated_by_another_process() {
    use super::super::super::oauth_file_lock::OAuthFileLock;

    let root = tempfile::tempdir().expect("temporary lock root");
    let backend: Arc<CredentialStore> = mock::Store::new().expect("create in-memory store");
    let store = KeychainOpenAiSiwcStore::with_store(Arc::clone(&backend));
    let reference = CredentialRef::from("oaiapp_cross-process-refresh-test");
    store
        .save_profile(&reference, &stored_profile(&required_scopes(), 1))
        .expect("save expired profile");
    let sessions = manager_with_jwks_at_lock_root(
        store.clone(),
        Url::parse("http://127.0.0.1:1/token").expect("unused token endpoint"),
        Url::parse("https://auth.openai.com/.well-known/openid-configuration")
            .expect("discovery endpoint"),
        Url::parse("https://auth.openai.com/.well-known/jwks.json").expect("JWKS endpoint"),
        root.path().to_path_buf(),
    );
    let process_a_lock = OAuthFileLock::acquire(root.path(), "openai", reference.as_str())
        .await
        .expect("hold the other process lock");
    let waiting_sessions = sessions.clone();
    let waiting_reference = reference.clone();
    let waiter = tokio::spawn(async move {
        waiting_sessions
            .valid_access_token(&waiting_reference)
            .await
    });
    tokio::time::sleep(Duration::from_millis(30)).await;
    assert!(
        !waiter.is_finished(),
        "refresh waits for the other process lock"
    );

    let mut rotated = stored_profile(&required_scopes(), unix_now().saturating_add(3600));
    rotated.access_token = "rotated-access-from-other-process".to_owned();
    rotated.refresh_token = "rotated-refresh-from-other-process".to_owned();
    store
        .save_profile(&reference, &rotated)
        .expect("save profile rotated by the other process");
    drop(process_a_lock);

    let token = waiter
        .await
        .expect("refresh task")
        .expect("fresh access token");
    assert_eq!(token.expose(), "rotated-access-from-other-process");
}
