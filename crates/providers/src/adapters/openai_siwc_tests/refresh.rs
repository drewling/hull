use super::*;

#[tokio::test]
async fn session_expiry_reads_saved_profile_without_refreshing_or_exposing_tokens() {
    let store = memory_store();
    let reference = CredentialRef::from("oaiapp_status-test");
    let expiry = unix_now().saturating_sub(30);
    store
        .save_profile(&reference, &stored_profile(&required_scopes(), expiry))
        .expect("save synthetic profile");
    let sessions = manager(
        store,
        Url::parse("https://auth.openai.com/api/accounts/oauth/token").unwrap(),
    );

    assert_eq!(
        sessions.session_expires_at(&reference).await.unwrap(),
        Some(expiry)
    );
}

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
