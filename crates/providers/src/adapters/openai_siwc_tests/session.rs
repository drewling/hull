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
