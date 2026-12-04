use super::*;
use futures_util::StreamExt;
use keyring_core::{api::CredentialStore, mock};
use std::collections::HashMap;
use std::sync::Mutex;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};

impl KeychainAnthropicOAuthStore {
    fn with_store(store: Arc<CredentialStore>) -> Self {
        Self {
            keychain: KeychainService::with_store(store, KEYCHAIN_SERVICE),
        }
    }
}

#[derive(Default)]
struct MemoryStore {
    tokens: Mutex<HashMap<String, StoredTokens>>,
}

impl OAuthStore for MemoryStore {
    fn load(&self, reference: &CredentialRef) -> Result<Option<StoredTokens>, OAuthError> {
        Ok(self.tokens.lock().unwrap().get(reference.as_str()).cloned())
    }

    fn save(&self, reference: &CredentialRef, tokens: &StoredTokens) -> Result<(), OAuthError> {
        self.tokens
            .lock()
            .unwrap()
            .insert(reference.as_str().to_owned(), tokens.clone());
        Ok(())
    }

    fn remove(&self, reference: &CredentialRef) -> Result<(), OAuthError> {
        self.tokens.lock().unwrap().remove(reference.as_str());
        Ok(())
    }
}

// Keep each lock root alive until all cloned managers and their async tasks are finished.
fn manager(
    store: Arc<MemoryStore>,
    token: Url,
) -> (AnthropicOAuthSessionManager, tempfile::TempDir) {
    let lock_root = tempfile::Builder::new()
        .prefix("hull-anthropic-oauth-test-locks-")
        .tempdir()
        .expect("isolated Anthropic OAuth lock root");
    let client = Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .user_agent(HULL_USER_AGENT)
        .build()
        .expect("fixture HTTP client");
    let sessions = AnthropicOAuthSessionManager {
        client,
        store,
        endpoints: Endpoints {
            authorization: Url::parse(AUTHORIZATION_URL).expect("authorization endpoint"),
            token,
        },
        lock_root: lock_root.path().to_path_buf(),
    };
    (sessions, lock_root)
}

async fn complete_with_callback(
    sessions: AnthropicOAuthSessionManager,
    attempt: AnthropicOAuthSignInAttempt,
    query: &str,
) -> Result<(), OAuthError> {
    let redirect_uri = Url::parse(&attempt.redirect_uri).unwrap();
    let port = redirect_uri.port().unwrap();
    let task = tokio::spawn(async move { sessions.complete_sign_in(attempt, None).await });
    let mut callback = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    let request = format!(
        "GET /callback?{query} HTTP/1.1\r\nHost: localhost:{port}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
    );
    callback.write_all(request.as_bytes()).await.unwrap();
    let mut response = Vec::new();
    callback.read_to_end(&mut response).await.unwrap();
    task.await.unwrap()
}

#[tokio::test]
async fn complete_sign_in_exchanges_bound_callback_and_saves_valid_inference_tokens() {
    let token_listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let token_address = token_listener.local_addr().unwrap();
    let token_url = Url::parse(&format!("http://{token_address}/oauth/token")).unwrap();
    let store = Arc::new(MemoryStore::default());
    let (sessions, _lock_root) = manager(Arc::clone(&store), token_url);
    let reference = CredentialRef::from("anthropic-account-complete-flow");
    let attempt = sessions.begin_sign_in(reference.clone()).await.unwrap();
    let query: HashMap<_, _> = attempt
        .authorization_url()
        .query_pairs()
        .into_owned()
        .collect();
    let state = query.get("state").unwrap().clone();
    let redirect = Url::parse(query.get("redirect_uri").unwrap()).unwrap();
    let port = redirect.port().unwrap();
    assert_eq!(attempt.authorization_url().host_str(), Some("claude.com"));
    assert_eq!(attempt.authorization_url().path(), "/cai/oauth/authorize");
    assert!(redirect.path().ends_with(CALLBACK_PATH));
    assert_eq!(query.get("response_type").map(String::as_str), Some("code"));
    assert_eq!(query.get("code").map(String::as_str), Some("true"));
    assert_eq!(query.get("client_id").map(String::as_str), Some(CLIENT_ID));
    assert_eq!(
        query.get("code_challenge_method").map(String::as_str),
        Some("S256")
    );
    assert_eq!(query.get("scope").map(String::as_str), Some(OAUTH_SCOPE));
    assert!(
        query
            .get("code_challenge")
            .is_some_and(|value| !value.is_empty())
    );
    let expected_state = state.clone();
    let manager_task = tokio::spawn({
        let sessions = sessions.clone();
        async move { sessions.complete_sign_in(attempt, None).await }
    });
    let token_task = tokio::spawn(async move {
        let (mut stream, _) = token_listener.accept().await.unwrap();
        let request = read_request(&mut stream).await;
        let request = String::from_utf8_lossy(&request);
        assert!(
            request
                .to_ascii_lowercase()
                .contains("content-type: application/json")
        );
        assert!(request.to_ascii_lowercase().contains("user-agent: hull/"));
        assert!(!request.contains("anthropic-beta:"));
        let body = request
            .split_once("\r\n\r\n")
            .map(|(_, body)| serde_json::from_str::<serde_json::Value>(body).unwrap())
            .unwrap();
        assert_eq!(body["grant_type"], "authorization_code");
        assert_eq!(body["code"], "code-test");
        assert_eq!(body["client_id"], CLIENT_ID);
        assert_eq!(
            body["redirect_uri"],
            format!("http://localhost:{}/callback", redirect.port().unwrap())
        );
        assert_eq!(body["state"], expected_state);
        assert!(
            body["code_verifier"]
                .as_str()
                .is_some_and(|verifier| (43..=128).contains(&verifier.len()))
        );
        let body = r#"{"access_token":"access-live-test","refresh_token":"refresh-live-test","expires_in":3600,"token_type":"Bearer","scope":"org:create_api_key user:profile user:inference user:sessions:claude_code user:mcp_servers user:file_upload"}"#;
        write_response(&mut stream, body).await;
    });
    let mut callback = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    let callback_request = format!(
        "GET /callback?code=code-test&state={state} HTTP/1.1\r\nHost: localhost:{port}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
    );
    callback
        .write_all(callback_request.as_bytes())
        .await
        .unwrap();
    let mut response = Vec::new();
    callback.read_to_end(&mut response).await.unwrap();
    assert!(String::from_utf8_lossy(&response).starts_with("HTTP/1.1 200 OK"));
    token_task.await.unwrap();
    manager_task.await.unwrap().expect("complete sign-in");
    let saved = store.load(&reference).unwrap().expect("stored token set");
    assert_eq!(saved.access_token, "access-live-test");
    assert_eq!(saved.refresh_token, "refresh-live-test");
    assert!(saved.scopes.iter().any(|scope| scope == "user:inference"));
    assert_eq!(
        sessions.session_expires_at(&reference).await.unwrap(),
        Some(saved.expires_at)
    );
}

#[tokio::test]
async fn wrong_state_and_sign_out_never_save_pending_authorizations() {
    let store = Arc::new(MemoryStore::default());
    let (sessions, _lock_root) = manager(Arc::clone(&store), Url::parse(TOKEN_URL).unwrap());
    let reference = CredentialRef::from("anthropic-account-invalid-callback");
    let attempt = sessions.begin_sign_in(reference.clone()).await.unwrap();
    assert!(
        complete_with_callback(sessions.clone(), attempt, "code=unused&state=wrong-state")
            .await
            .is_err()
    );
    assert!(store.load(&reference).unwrap().is_none());

    let attempt = sessions.begin_sign_in(reference.clone()).await.unwrap();
    sessions.sign_out(&reference, None).await.unwrap();
    let query: HashMap<_, _> = attempt
        .authorization_url()
        .query_pairs()
        .into_owned()
        .collect();
    let state = query.get("state").unwrap();
    assert!(
        complete_with_callback(sessions, attempt, &format!("code=unused&state={state}"))
            .await
            .is_err()
    );
    assert!(store.load(&reference).unwrap().is_none());
}

#[tokio::test]
async fn cancelling_reauthentication_preserves_the_existing_session() {
    let store = Arc::new(MemoryStore::default());
    let reference = CredentialRef::from("anthropic-account-cancelled");
    store
        .save(
            &reference,
            &StoredTokens {
                access_token: "old-access-test".to_owned(),
                refresh_token: "old-refresh-test".to_owned(),
                expires_at: unix_now() + 3600,
                scopes: vec!["user:inference".to_owned()],
            },
        )
        .expect("save existing session");
    let (sessions, _lock_root) = manager(
        Arc::clone(&store),
        Url::parse(TOKEN_URL).expect("token endpoint"),
    );
    let attempt = sessions
        .begin_sign_in(reference.clone())
        .await
        .expect("begin sign-in");
    let query: HashMap<_, _> = attempt
        .authorization_url()
        .query_pairs()
        .into_owned()
        .collect();
    let state = query.get("state").expect("authorization state");

    assert!(matches!(
        complete_with_callback(
            sessions,
            attempt,
            &format!("error=access_denied&state={state}")
        )
        .await,
        Err(OAuthError::UserCancelled)
    ));
    let saved = store
        .load(&reference)
        .expect("load session")
        .expect("session remains");
    assert_eq!(saved.access_token, "old-access-test");
    assert_eq!(saved.refresh_token, "old-refresh-test");
}

#[tokio::test]
async fn complete_sign_in_rejects_a_response_without_inference_scope() {
    let token_listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let token_url = Url::parse(&format!(
        "http://{}/oauth/token",
        token_listener.local_addr().unwrap()
    ))
    .unwrap();
    let store = Arc::new(MemoryStore::default());
    let (sessions, _lock_root) = manager(Arc::clone(&store), token_url);
    let reference = CredentialRef::from("anthropic-account-missing-scope");
    let attempt = sessions.begin_sign_in(reference.clone()).await.unwrap();
    let query: HashMap<_, _> = attempt
        .authorization_url()
        .query_pairs()
        .into_owned()
        .collect();
    let state = query.get("state").unwrap().clone();
    let token_task = tokio::spawn(async move {
        let (mut stream, _) = token_listener.accept().await.unwrap();
        let _test_result = read_request(&mut stream).await;
        write_response(
            &mut stream,
            r#"{"access_token":"scope-test-access","refresh_token":"scope-test-refresh","expires_in":3600,"token_type":"Bearer","scope":"user:profile"}"#,
        )
        .await;
    });
    assert!(
        complete_with_callback(sessions, attempt, &format!("code=scope-test&state={state}"))
            .await
            .is_err()
    );
    token_task.await.unwrap();
    assert!(store.load(&reference).unwrap().is_none());
}

#[tokio::test]
async fn claude_code_login_imports_wrapped_and_bare_shapes() {
    let directory = tempfile::tempdir().unwrap();
    let file = directory.path().join(".credentials.json");
    std::fs::write(
        &file,
        r#"{"claudeAiOauth":{"accessToken":"claude-code-access-test","refreshToken":"claude-code-refresh-test","expiresAt":4102444800000,"scopes":["user:inference","user:profile"]}}"#,
    )
    .unwrap();
    let wrapped = parse_claude_code_credentials(&std::fs::read(&file).unwrap()).unwrap();
    assert_eq!(wrapped.access_token, "claude-code-access-test");
    assert_eq!(wrapped.refresh_token, "claude-code-refresh-test");
    assert_eq!(wrapped.expires_at, 4_102_444_800);

    let bare = br#"{"accessToken":"a","refreshToken":"r","expiresAt":"2100-01-01T00:00:00Z","scopes":"user:profile user:inference"}"#;
    let bare = parse_claude_code_credentials(bare).unwrap();
    assert_eq!(bare.expires_at, 4_102_444_800);
    assert!(bare.scopes.iter().any(|scope| scope == "user:inference"));
    let offset =
        br#"{"accessToken":"a","refreshToken":"r","expiresAt":"2100-01-01T05:30:00+05:30"}"#;
    assert_eq!(
        parse_claude_code_credentials(offset).unwrap().expires_at,
        bare.expires_at
    );
    let before_epoch =
        br#"{"accessToken":"a","refreshToken":"r","expiresAt":"1969-12-31T23:59:59.5Z"}"#;
    assert!(parse_claude_code_credentials(before_epoch).is_none());
    let no_scopes = br#"{"accessToken":"a","refreshToken":"r","expiresAt":1000}"#;
    assert!(parse_claude_code_credentials(no_scopes).is_some());
    let no_inference =
        br#"{"accessToken":"a","refreshToken":"r","expiresAt":1000,"scopes":["user:profile"]}"#;
    assert!(parse_claude_code_credentials(no_inference).is_none());
}

#[tokio::test]
async fn refresh_uses_oauth_beta_and_retains_unrotated_refresh_token() {
    let token_listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let token_address = token_listener.local_addr().unwrap();
    let token_url = Url::parse(&format!("http://{token_address}/oauth/token")).unwrap();
    let store = Arc::new(MemoryStore::default());
    let reference = CredentialRef::from("anthropic-account-refresh-flow");
    store
        .save(
            &reference,
            &StoredTokens {
                access_token: "old-access-test".to_owned(),
                refresh_token: "retained-refresh-test".to_owned(),
                expires_at: 1,
                scopes: vec!["user:inference".to_owned()],
            },
        )
        .unwrap();
    let (sessions, _lock_root) = manager(Arc::clone(&store), token_url);
    let token_task = tokio::spawn(async move {
        let (mut stream, _) = token_listener.accept().await.unwrap();
        let request = read_request(&mut stream).await;
        let request = String::from_utf8_lossy(&request).to_ascii_lowercase();
        assert!(request.contains("anthropic-beta: oauth-2025-04-20"));
        assert!(request.contains("grant_type\":\"refresh_token\""));
        assert!(request.contains(&format!("\"scope\":\"{REFRESH_SCOPE}\"")));
        let body =
            r#"{"access_token":"refreshed-access-test","expires_in":3600,"token_type":"Bearer"}"#;
        write_response(&mut stream, body).await;
    });
    let token = sessions.valid_access_token(&reference).await.unwrap();
    assert_eq!(token.expose(), "refreshed-access-test");
    token_task.await.unwrap();
    let saved = store.load(&reference).unwrap().unwrap();
    assert_eq!(saved.access_token, "refreshed-access-test");
    assert_eq!(saved.refresh_token, "retained-refresh-test");
}

#[tokio::test]
async fn subscription_catalog_uses_bearer_and_returns_all_account_pages() {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let store = Arc::new(MemoryStore::default());
    let reference = CredentialRef::from("synthetic-catalog-account");
    store
        .save(
            &reference,
            &StoredTokens {
                access_token: "synthetic-access".into(),
                refresh_token: "synthetic-refresh".into(),
                expires_at: unix_now() + 3600,
                scopes: vec!["user:inference".into()],
            },
        )
        .unwrap();
    let (sessions, _lock_root) = manager(store, Url::parse("http://127.0.0.1:1/token").unwrap());
    let adapter = super::super::AnthropicAdapter::with_subscription_oauth_base_url(
        crate::ProviderId::from("anthropic"),
        endpoint.clone(),
        Arc::new(sessions),
    );
    let route = crate::Route::new(
        crate::RouteId::from("synthetic"),
        crate::ProviderId::from("anthropic"),
        endpoint,
        "synthetic",
        Some(reference),
    );
    let server = tokio::spawn(async move {
        for (cursor, body) in [
            (
                None,
                r#"{"data":[{"id":"model-first"}],"has_more":true,"last_id":"model-first"}"#,
            ),
            (
                Some("after_id=model-first"),
                r#"{"data":[{"id":"model-second"}],"has_more":false}"#,
            ),
        ] {
            let (mut stream, _) = listener.accept().await.unwrap();
            let request = read_request(&mut stream).await;
            let request = String::from_utf8_lossy(&request).to_ascii_lowercase();
            assert!(request.starts_with("get /v1/models?"));
            assert!(request.contains("authorization: bearer synthetic-access"));
            assert!(request.contains("anthropic-beta: oauth-2025-04-20"));
            if let Some(cursor) = cursor {
                assert!(request.contains(cursor));
            }
            write_response(&mut stream, body).await;
        }
    });
    let catalog =
        crate::Provider::list_models(&adapter, &route, tokio_util::sync::CancellationToken::new())
            .await
            .unwrap();
    assert_eq!(
        catalog
            .models
            .iter()
            .map(|model| model.id.as_str())
            .collect::<Vec<_>>(),
        ["model-first", "model-second"]
    );
    assert_eq!(catalog.completeness, crate::ModelListCompleteness::Complete);
    server.await.unwrap();
}

#[tokio::test]
async fn subscription_catalog_preserves_http_failure_statuses() {
    for status in [401, 403, 404] {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let endpoint = format!("http://{}", listener.local_addr().unwrap());
        let store = Arc::new(MemoryStore::default());
        let reference = CredentialRef::from("synthetic-catalog-denial");
        store
            .save(
                &reference,
                &StoredTokens {
                    access_token: "synthetic-access".into(),
                    refresh_token: "synthetic-refresh".into(),
                    expires_at: unix_now() + 3600,
                    scopes: vec!["user:inference".into()],
                },
            )
            .unwrap();
        let (sessions, _lock_root) =
            manager(store, Url::parse("http://127.0.0.1:1/token").unwrap());
        let adapter = super::super::AnthropicAdapter::with_subscription_oauth_base_url(
            crate::ProviderId::from("anthropic"),
            endpoint.clone(),
            Arc::new(sessions),
        );
        let route = crate::Route::new(
            crate::RouteId::from("synthetic"),
            crate::ProviderId::from("anthropic"),
            endpoint,
            "synthetic",
            Some(reference),
        );
        let server = tokio::spawn(async move {
            use tokio::io::AsyncWriteExt as _;
            let (mut stream, _) = listener.accept().await.unwrap();
            let _ = read_request(&mut stream).await;
            stream
                .write_all(
                    format!(
                        "HTTP/1.1 {status} Test\r\ncontent-length: 0\r\nconnection: close\r\n\r\n"
                    )
                    .as_bytes(),
                )
                .await
                .unwrap();
        });
        let result = crate::Provider::list_models(
            &adapter,
            &route,
            tokio_util::sync::CancellationToken::new(),
        )
        .await;
        assert!(
            matches!(result, Err(crate::ProviderError::HttpResponse { status: actual, .. }) if actual == status)
        );
        server.await.unwrap();
    }
}

#[tokio::test]
async fn catalog_distinguishes_oauth_refresh_refusal_from_transient_failure() {
    for status in [400, 403, 503] {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let token_url = Url::parse(&format!(
            "http://{}/oauth/token",
            listener.local_addr().unwrap()
        ))
        .unwrap();
        let store = Arc::new(MemoryStore::default());
        let reference = CredentialRef::from("synthetic-catalog-refresh");
        store
            .save(
                &reference,
                &StoredTokens {
                    access_token: "expired-synthetic".into(),
                    refresh_token: "synthetic".into(),
                    expires_at: 1,
                    scopes: vec!["user:inference".into()],
                },
            )
            .unwrap();
        let (sessions, _lock_root) = manager(store, token_url);
        let endpoint = "http://127.0.0.1:12345";
        let adapter = super::super::AnthropicAdapter::with_subscription_oauth_base_url(
            crate::ProviderId::from("anthropic"),
            endpoint.to_owned(),
            Arc::new(sessions),
        );
        let route = crate::Route::new(
            crate::RouteId::from("synthetic"),
            crate::ProviderId::from("anthropic"),
            endpoint,
            "synthetic",
            Some(reference),
        );
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let _ = read_request(&mut stream).await;
            use tokio::io::AsyncWriteExt as _;
            let body = match status {
                400 => r#"{"error":"invalid_grant"}"#,
                403 => r#"{"error":"synthetic-secret-must-not-leak"}"#,
                _ => "",
            };
            stream
                .write_all(
                    format!(
                        "HTTP/1.1 {status} Test\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                        body.len()
                    )
                    .as_bytes(),
                )
                .await
                .unwrap();
        });
        let result = crate::Provider::list_models(
            &adapter,
            &route,
            tokio_util::sync::CancellationToken::new(),
        )
        .await;
        server.await.unwrap();
        assert!(matches!(
            result,
            Err(crate::ProviderError::HttpResponse { status: actual, ref message, .. })
                if actual == status && message.as_deref() == (status == 400).then_some("invalid_grant")
        ));
    }
}

#[tokio::test]
async fn superseded_sign_in_and_sign_out_cannot_mutate_saved_tokens() {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let token_url = Url::parse(&format!(
        "http://{}/oauth/token",
        listener.local_addr().unwrap()
    ))
    .unwrap();
    let store = Arc::new(MemoryStore::default());
    let reference = CredentialRef::from("synthetic-superseded-operation");
    let existing = StoredTokens {
        access_token: "current-synthetic-access".into(),
        refresh_token: "current-synthetic-refresh".into(),
        expires_at: unix_now() + 3600,
        scopes: vec!["user:inference".into()],
    };
    store.save(&reference, &existing).unwrap();
    let (sessions, _lock_root) = manager(store.clone(), token_url);
    let attempt = sessions.begin_sign_in(reference.clone()).await.unwrap();
    let port = Url::parse(&attempt.redirect_uri).unwrap().port().unwrap();
    let state = attempt.state.clone();
    let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let observed = calls.clone();
    let reject: super::super::CredentialCommit = Arc::new(move |_| {
        observed.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Err(OAuthError::Other)
    });
    let completion = tokio::spawn({
        let sessions = sessions.clone();
        let reject = reject.clone();
        async move { sessions.complete_sign_in(attempt, Some(reject)).await }
    });
    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let _request = read_request(&mut stream).await;
        write_response(&mut stream, r#"{"access_token":"rejected-synthetic","refresh_token":"rejected-refresh","expires_in":3600,"token_type":"Bearer","scope":"user:inference"}"#).await;
    });
    let mut callback = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    callback.write_all(format!("GET /callback?code=synthetic&state={state} HTTP/1.1\r\nHost: localhost:{port}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").as_bytes()).await.unwrap();
    let mut response = Vec::new();
    callback.read_to_end(&mut response).await.unwrap();
    server.await.unwrap();
    assert!(completion.await.unwrap().is_err());
    assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1);
    assert_eq!(
        store.load(&reference).unwrap().unwrap().access_token,
        existing.access_token
    );
    let before = *profile_lock(&reference).lock().await;
    assert!(sessions.sign_out(&reference, Some(reject)).await.is_err());
    assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 2);
    assert_eq!(*profile_lock(&reference).lock().await, before);
    assert_eq!(
        store.load(&reference).unwrap().unwrap().refresh_token,
        existing.refresh_token
    );
}

#[tokio::test]
async fn anthropic_provider_sends_bearer_and_subscription_beta_for_oauth_sessions() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let server = std::thread::spawn(move || {
        use std::io::Write as _;

        let (mut stream, _) = listener.accept().unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let request = read_blocking_request(&mut stream);
        stream
            .write_all(b"HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nanthropic-ratelimit-requests-limit: 50\r\nanthropic-ratelimit-requests-remaining: 10\r\nanthropic-ratelimit-requests-reset: 2026-10-24T10:00:00Z\r\nanthropic-ratelimit-tokens-limit: 1500\r\nanthropic-ratelimit-tokens-remaining: 500\r\nanthropic-ratelimit-input-tokens-limit: 1000\r\nanthropic-ratelimit-input-tokens-remaining: 600\r\nanthropic-ratelimit-output-tokens-limit: 300\r\nanthropic-ratelimit-output-tokens-remaining: 300\r\ncontent-length: 0\r\nconnection: close\r\n\r\n")
            .unwrap();
        String::from_utf8(request).unwrap()
    });
    let store = Arc::new(MemoryStore::default());
    let reference = CredentialRef::from("anthropic-account-provider-request");
    store
        .save(
            &reference,
            &StoredTokens {
                access_token: "adapter-access-test".to_owned(),
                refresh_token: "adapter-refresh-test".to_owned(),
                expires_at: unix_now() + 3600,
                scopes: vec!["user:inference".to_owned()],
            },
        )
        .unwrap();
    let (sessions, _lock_root) = manager(store, Url::parse(TOKEN_URL).unwrap());
    let sessions = Arc::new(sessions);
    let endpoint = format!("http://{address}");
    let adapter = super::super::AnthropicAdapter::with_subscription_oauth_base_url(
        crate::ProviderId::from("anthropic"),
        endpoint.clone(),
        sessions,
    );
    let route = crate::Route::new(
        crate::RouteId::from("oauth-route"),
        crate::ProviderId::from("anthropic"),
        endpoint,
        "claude-test-model",
        Some(reference),
    );
    let request = crate::ProviderRequest::new(
        route,
        vec![
            hull_core::Message::new(
                hull_core::MessageId::new(),
                hull_core::Role::System,
                vec![hull_core::ContentBlock::Text {
                    text: "Hull system instructions".to_owned(),
                }],
            ),
            hull_core::Message::new(
                hull_core::MessageId::new(),
                hull_core::Role::User,
                vec![hull_core::ContentBlock::Text {
                    text: "hello".to_owned(),
                }],
            ),
        ],
        Vec::new(),
        Some(64),
    );
    let stream = crate::Provider::stream(
        &adapter,
        request,
        tokio_util::sync::CancellationToken::new(),
    )
    .await
    .expect("provider accepts OAuth session");
    let events = stream.collect::<Vec<_>>().await;
    assert_rate_limit_event(&events, 0, crate::RateLimitWindowKind::Requests, 0.8);
    assert_rate_limit_event(&events, 1, crate::RateLimitWindowKind::Tokens, 2.0 / 3.0);
    assert_rate_limit_event(&events, 2, crate::RateLimitWindowKind::InputTokens, 0.4);
    assert_rate_limit_event(&events, 3, crate::RateLimitWindowKind::OutputTokens, 0.0);
    assert!(events.last().is_some_and(Result::is_err));
    let captured = server.join().unwrap();
    let lower = captured.to_ascii_lowercase();
    assert!(lower.starts_with("post /v1/messages?beta=true http/1.1"));
    assert!(lower.contains("authorization: bearer adapter-access-test"));
    assert!(lower.contains("user-agent: hull/"));
    assert!(lower.contains("anthropic-beta: oauth-2025-04-20,interleaved-thinking-2025-05-14,context-management-2025-06-27,prompt-caching-scope-2026-01-05,effort-2025-11-24"));
    assert!(!lower.contains("claude-code-20250219"));
    assert!(!lower.contains("x-api-key:"));
    let body = captured.split_once("\r\n\r\n").unwrap().1;
    let body: serde_json::Value = serde_json::from_str(body).unwrap();
    assert_eq!(
        body["system"][0]["text"],
        "x-anthropic-billing-header: cc_version=2.1.280; cc_entrypoint=sdk-cli; cch=33f85;"
    );
    assert_eq!(body["system"][1]["text"], "Hull system instructions");
}

fn assert_rate_limit_event(
    events: &[Result<crate::ProviderEvent, crate::ProviderError>],
    index: usize,
    kind: crate::RateLimitWindowKind,
    used_fraction: f32,
) {
    let Some(Ok(crate::ProviderEvent::RateLimitWindow(window))) = events.get(index) else {
        panic!("expected rate-limit event at index {index}");
    };
    assert_eq!(window.kind, kind);
    assert_eq!(window.used_fraction, Some(used_fraction));
}

fn read_blocking_request(stream: &mut std::net::TcpStream) -> Vec<u8> {
    use std::io::Read as _;
    let mut request = Vec::new();
    let mut chunk = [0_u8; 1024];
    loop {
        let count = stream.read(&mut chunk).unwrap();
        assert_ne!(count, 0, "request ended before body completed");
        request.extend_from_slice(&chunk[..count]);
        let Some(header_end) = request.windows(4).position(|window| window == b"\r\n\r\n") else {
            continue;
        };
        let headers = String::from_utf8_lossy(&request[..header_end]);
        let length = headers
            .lines()
            .find_map(|line| {
                let (name, value) = line.split_once(':')?;
                name.eq_ignore_ascii_case("content-length")
                    .then(|| value.trim().parse::<usize>().ok())
                    .flatten()
            })
            .unwrap_or(0);
        if request.len() >= header_end + 4 + length {
            return request;
        }
    }
}

async fn read_request(stream: &mut TcpStream) -> Vec<u8> {
    let mut request = Vec::new();
    let mut chunk = [0_u8; 1024];
    loop {
        let count = stream.read(&mut chunk).await.unwrap();
        assert_ne!(count, 0, "request ended before body completed");
        request.extend_from_slice(&chunk[..count]);
        let Some(header_end) = request.windows(4).position(|window| window == b"\r\n\r\n") else {
            continue;
        };
        let headers = String::from_utf8_lossy(&request[..header_end]);
        let length = headers
            .lines()
            .find_map(|line| {
                let (name, value) = line.split_once(':')?;
                name.eq_ignore_ascii_case("content-length")
                    .then(|| value.trim().parse::<usize>().ok())
                    .flatten()
            })
            .unwrap_or(0);
        if request.len() >= header_end + 4 + length {
            return request;
        }
    }
}

async fn write_response(stream: &mut TcpStream, body: &str) {
    let response = format!(
        "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(response.as_bytes()).await.unwrap();
}

#[test]
fn keychain_store_isolates_subscription_tokens_and_secret_debug_is_redacted() {
    let backend: Arc<CredentialStore> = mock::Store::new().unwrap();
    let reference = CredentialRef::from("account-keychain-boundary-test");
    let console_entry = backend
        .build(
            "com.hull.desktop.anthropic-subscription-oauth",
            reference.as_str(),
            None,
        )
        .unwrap();
    let console_tokens = r#"{"access_token":"old-console-access","refresh_token":"old-console-refresh","expires_at":4102444800,"scopes":["user:inference"]}"#;
    console_entry.set_password(console_tokens).unwrap();

    let store = KeychainAnthropicOAuthStore::with_store(Arc::clone(&backend));
    assert!(store.load(&reference).unwrap().is_none());
    let tokens = StoredTokens {
        access_token: "hidden-access-value".to_owned(),
        refresh_token: "hidden-refresh-value".to_owned(),
        expires_at: unix_now() + 3600,
        scopes: vec!["user:inference".to_owned()],
    };
    store.save(&reference, &tokens).unwrap();
    let entry = backend
        .build(KEYCHAIN_SERVICE, reference.as_str(), None)
        .unwrap();
    let value = entry.get_password().unwrap();
    assert!(value.contains("hidden-access-value"));
    assert!(!format!("{tokens:?}").contains("hidden-access-value"));
    assert!(!format!("{store:?}").contains("hidden-access-value"));
    assert_eq!(console_entry.get_password().unwrap(), console_tokens);
    store.remove(&reference).unwrap();
    store.remove(&reference).unwrap();
    assert_eq!(console_entry.get_password().unwrap(), console_tokens);
}

#[tokio::test]
async fn valid_access_token_preserves_keychain_access_denial_without_exposing_details() {
    let backend: Arc<CredentialStore> = mock::Store::new().unwrap();
    let reference = CredentialRef::from("anthropic-keychain-denial-test");
    let entry = backend
        .build(KEYCHAIN_SERVICE, reference.as_str(), None)
        .unwrap();
    entry
        .as_any()
        .downcast_ref::<mock::Cred>()
        .unwrap()
        .set_error(keyring_core::error::Error::NoStorageAccess(Box::new(
            std::io::Error::other("private platform detail"),
        )));

    let store = Arc::new(KeychainAnthropicOAuthStore::with_store(backend));
    let client = Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .user_agent(HULL_USER_AGENT)
        .build()
        .unwrap();
    let lock_root = tempfile::Builder::new()
        .prefix("hull-anthropic-oauth-test-locks-")
        .tempdir()
        .expect("isolated Anthropic OAuth lock root");
    let sessions = AnthropicOAuthSessionManager {
        client,
        store,
        endpoints: Endpoints::production().expect("production endpoints"),
        lock_root: lock_root.path().to_path_buf(),
    };

    let Err(error) = sessions.valid_access_token(&reference).await else {
        panic!("Keychain denial must reach the caller");
    };
    assert!(error.is_keychain_denied());
    assert_eq!(error.to_string(), "sign-in failed");
    assert!(!format!("{error:?}").contains("private platform detail"));
}
