use super::*;

#[tokio::test]
async fn sign_in_request_uses_pkce_required_scopes_and_a_stable_hull_host_id() {
    let sessions = manager(
        memory_store(),
        Url::parse("https://auth.openai.com/api/accounts/oauth/token").expect("token URL"),
    );

    let first = sessions
        .begin_sign_in(None)
        .await
        .expect("begin first sign-in");
    let first_query = first
        .authorization_url()
        .query_pairs()
        .map(|(key, value)| (key.into_owned(), value.into_owned()))
        .collect::<HashMap<_, _>>();
    assert_eq!(
        first_query.get("client_id").map(AsRef::as_ref),
        Some("dynamic_agent_client")
    );
    assert_eq!(
        first_query.get("agent_name_hint").map(AsRef::as_ref),
        Some("Hull")
    );
    assert_eq!(
        first_query.get("response_type").map(AsRef::as_ref),
        Some("code")
    );
    assert_eq!(
        first_query.get("code_challenge_method").map(AsRef::as_ref),
        Some("S256")
    );
    let scopes = first_query.get("scope").expect("requested scopes");
    for scope in [
        "openid",
        "profile",
        "email",
        "offline_access",
        "resource.invoke",
        "chatgpt.tokens.use.direct",
    ] {
        assert!(
            scopes
                .split_ascii_whitespace()
                .any(|candidate| candidate == scope)
        );
    }
    assert_eq!(
        first_query.get("resource").map(AsRef::as_ref),
        Some(RESOURCE)
    );
    let first_host = first_query
        .get("ext_agent_host_id")
        .expect("stable host id")
        .clone();
    assert!(first_host.starts_with("urn:uuid:"));
    assert_eq!(first_host.len(), "urn:uuid:".len() + 36);
    assert_eq!(first_host.as_bytes()["urn:uuid:".len() + 14], b'4');
    assert!(matches!(
        first_host.as_bytes()["urn:uuid:".len() + 19],
        b'8'..=b'b'
    ));
    drop(first);

    let second = sessions
        .begin_sign_in(None)
        .await
        .expect("begin second sign-in");
    let second_query = second
        .authorization_url()
        .query_pairs()
        .map(|(key, value)| (key.into_owned(), value.into_owned()))
        .collect::<HashMap<_, _>>();
    assert_eq!(second_query.get("ext_agent_host_id"), Some(&first_host));
    drop(second);
}

#[tokio::test]
async fn callback_accepts_the_exact_loopback_host_and_returns_a_correct_response_length() {
    let listener = TcpListener::bind(("127.0.0.1", 0))
        .await
        .expect("bind callback");
    let address = listener.local_addr().expect("callback address");
    let redirect = format!("http://127.0.0.1:{}{CALLBACK_PATH}", address.port());
    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.expect("accept callback");
        parse_callback(stream, &redirect).await
    });
    let mut client = TcpStream::connect(address).await.expect("connect callback");
    let request = format!(
        "GET {CALLBACK_PATH}?state=state-value&code=authorization-code&client_id=oaiapp_issued HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        address.port()
    );
    client
        .write_all(request.as_bytes())
        .await
        .expect("send callback");
    let result = server.await.expect("callback task");
    let mut response = Vec::new();
    client
        .read_to_end(&mut response)
        .await
        .expect("read callback response");
    let response = String::from_utf8(response).expect("HTTP response text");
    let body = response.split_once("\r\n\r\n").expect("response body").1;
    let declared_length = response
        .lines()
        .find_map(|line| {
            let (name, value) = line.split_once(':')?;
            name.eq_ignore_ascii_case("content-length")
                .then(|| value.trim().parse::<usize>().ok())
                .flatten()
        })
        .expect("content length");
    assert_eq!(declared_length, body.len());
    let callback = result.expect("valid callback");
    assert_eq!(callback.state, "state-value");
    assert_eq!(callback.code.as_deref(), Some("authorization-code"));
    assert_eq!(callback.client_id.as_deref(), Some("oaiapp_issued"));
}

#[tokio::test]
async fn callback_rejects_wrong_host_and_nonempty_request_body() {
    assert!(callback_request(|port| {
        format!(
            "GET {CALLBACK_PATH}?state=s&code=c HTTP/1.1\r\nHost: attacker.invalid:{port}\r\n\r\n"
        )
    })
    .await
    .is_err());

    assert!(callback_request(|port| {
        format!(
            "GET {CALLBACK_PATH}?state=s&code=c HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Length: 3\r\n\r\nabc"
        )
    })
    .await
    .is_err());
}

#[tokio::test]
async fn complete_sign_in_validates_callback_and_signed_identity_before_persisting() {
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
    let backend: Arc<CredentialStore> = mock::Store::new().expect("create in-memory store");
    let store = KeychainOpenAiSiwcStore::with_store(Arc::clone(&backend));
    let sessions = manager_with_jwks(
        store.clone(),
        token_endpoint,
        Url::parse("https://auth.openai.com/.well-known/openid-configuration")
            .expect("discovery endpoint"),
        jwks_endpoint,
    );
    let attempt = sessions.begin_sign_in(None).await.expect("begin sign-in");
    let issued_client_id = "oaiapp_hull-issued";
    let id_token = signed_id_token(
        &attempt.nonce,
        issued_client_id,
        ISSUER,
        unix_now() + 3600,
        "hull-account-subject",
        jsonwebtoken::Algorithm::RS256,
        "test-kid",
    );
    let response = json!({
        "access_token": "verified-access-test",
        "refresh_token": "verified-refresh-test",
        "id_token": id_token,
        "token_type": "Bearer",
        "expires_in": 3600,
        "scope": "openid profile email offline_access resource.invoke chatgpt.tokens.use.direct"
    })
    .to_string();
    let token_server = tokio::spawn(async move {
        let (mut stream, _) = token_listener
            .accept()
            .await
            .expect("accept token exchange");
        let request = read_http_request(&mut stream).await;
        let request = String::from_utf8_lossy(&request);
        let form = request.split_once("\r\n\r\n").expect("token form body").1;
        let fields = url::form_urlencoded::parse(form.as_bytes()).collect::<HashMap<_, _>>();
        assert_eq!(
            fields.get("client_id").map(AsRef::as_ref),
            Some(issued_client_id)
        );
        assert_eq!(
            fields.get("grant_type").map(AsRef::as_ref),
            Some("authorization_code")
        );
        let wire = format!(
            "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{response}",
            response.len()
        );
        stream
            .write_all(wire.as_bytes())
            .await
            .expect("write token response");
    });
    let jwks_server = tokio::spawn(serve_jwks(jwks_listener, 1));
    let callback_address = attempt.listener.local_addr().expect("callback address");
    let callback_state = attempt.state.clone();
    let complete = {
        let sessions = sessions.clone();
        tokio::spawn(async move { sessions.complete_sign_in(attempt).await })
    };
    send_wrong_host_callback(callback_address).await;
    send_callback(callback_address, &callback_state, Some(issued_client_id)).await;

    let reference = complete
        .await
        .expect("complete sign-in task")
        .expect("complete validated sign-in");
    assert_eq!(reference.as_str(), issued_client_id);
    let profile = store
        .load_profile(&reference)
        .expect("read persisted profile")
        .expect("profile persisted after validation");
    assert_eq!(profile.client_id, issued_client_id);
    assert_eq!(profile.subject, "hull-account-subject");
    assert_eq!(profile.access_token, "verified-access-test");
    assert_eq!(profile.refresh_token, "verified-refresh-test");
    require_plan_scopes(&profile.scopes.iter().cloned().collect())
        .expect("required plan scopes persisted");
    token_server.await.expect("token fixture task");
    jwks_server.await.expect("JWKS fixture task");
}

#[tokio::test]
async fn complete_sign_in_rejects_wrong_state_and_client_id_before_token_exchange() {
    let backend: Arc<CredentialStore> = mock::Store::new().expect("create in-memory store");
    let store = KeychainOpenAiSiwcStore::with_store(Arc::clone(&backend));
    let reference = CredentialRef::from("oaiapp_state-test");
    store
        .save_profile(
            &reference,
            &stored_profile_for("oaiapp_state-test", &required_scopes(), unix_now() + 3600),
        )
        .expect("save existing registration");
    let sessions = manager(
        store.clone(),
        Url::parse("http://127.0.0.1:1/token").expect("unused token endpoint"),
    );

    for (callback_state, callback_client_id) in [
        ("wrong-state", "oaiapp_state-test"),
        ("placeholder", "oaiapp_other"),
    ] {
        let attempt = sessions
            .begin_sign_in(Some(reference.clone()))
            .await
            .expect("begin reauthorization");
        let callback_address = attempt.listener.local_addr().expect("callback address");
        let expected_state = attempt.state.clone();
        let callback_state = if callback_state == "placeholder" {
            expected_state.as_str()
        } else {
            callback_state
        };
        let complete = {
            let sessions = sessions.clone();
            tokio::spawn(async move { sessions.complete_sign_in(attempt).await })
        };
        send_callback(callback_address, callback_state, Some(callback_client_id)).await;
        assert!(complete.await.expect("complete-sign-in task").is_err());
    }

    let unchanged = store
        .load_profile(&reference)
        .expect("load unchanged registration")
        .expect("registration remains stored");
    assert_eq!(unchanged.access_token, "old-access-test");
    assert_eq!(unchanged.client_id, "oaiapp_state-test");
}

#[tokio::test]
async fn complete_sign_in_does_not_store_a_session_without_direct_use_scope() {
    let listener = TcpListener::bind(("127.0.0.1", 0))
        .await
        .expect("bind token fixture");
    let endpoint = Url::parse(&format!(
        "http://{}/token",
        listener.local_addr().expect("token address")
    ))
    .expect("token endpoint");
    let backend: Arc<CredentialStore> = mock::Store::new().expect("create in-memory store");
    let store = KeychainOpenAiSiwcStore::with_store(Arc::clone(&backend));
    let sessions = manager(store.clone(), endpoint);
    let attempt = sessions.begin_sign_in(None).await.expect("begin sign-in");
    let issued_client_id = "oaiapp_scope-test";
    let response = json!({
        "access_token": "scope-test-access",
        "refresh_token": "scope-test-refresh",
        "id_token": "not-validated-before-scope-check",
        "token_type": "Bearer",
        "expires_in": 3600,
        "scope": "openid profile email offline_access resource.invoke"
    })
    .to_string();
    let token_server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.expect("accept token exchange");
        let _request = read_http_request(&mut stream).await;
        let wire = format!(
            "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{response}",
            response.len()
        );
        stream
            .write_all(wire.as_bytes())
            .await
            .expect("write token response");
    });
    let callback_address = attempt.listener.local_addr().expect("callback address");
    let callback_state = attempt.state.clone();
    let complete = {
        let sessions = sessions.clone();
        tokio::spawn(async move { sessions.complete_sign_in(attempt).await })
    };
    send_callback(callback_address, &callback_state, Some(issued_client_id)).await;
    assert!(complete.await.expect("complete-sign-in task").is_err());
    token_server.await.expect("token fixture task");
    assert!(
        store
            .load_profile(&CredentialRef::from(issued_client_id))
            .expect("check unpersisted profile")
            .is_none()
    );
}

#[tokio::test]
async fn begin_sign_in_preserves_keychain_access_denial_without_exposing_details() {
    let backend: Arc<CredentialStore> = mock::Store::new().expect("create in-memory store");
    let store = KeychainOpenAiSiwcStore::with_store(Arc::clone(&backend));
    let entry = store.entry(HOST_ID_ACCOUNT).expect("build host-id entry");
    entry
        .as_any()
        .downcast_ref::<mock::Cred>()
        .expect("mock credential")
        .set_error(keyring_core::error::Error::NoStorageAccess(Box::new(
            std::io::Error::other("private platform detail"),
        )));
    let sessions = manager(store, Url::parse(TOKEN_ENDPOINT).expect("token endpoint"));

    let Err(error) = sessions.begin_sign_in(None).await else {
        panic!("Keychain denial must block sign-in");
    };
    assert!(error.is_keychain_denied());
    assert_eq!(error.to_string(), "OpenAI sign-in failed");
    assert!(!format!("{error:?}").contains("private platform detail"));
}
