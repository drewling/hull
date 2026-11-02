use super::*;
use futures_util::StreamExt;
use keyring_core::{api::CredentialStore, mock};
use std::sync::{
    Mutex,
    atomic::{AtomicBool, Ordering},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};

#[test]
fn oauth_error_retains_source_without_exposing_it_in_safe_diagnostics() {
    let marker = "private transport detail";
    let error = AnthropicOAuthError::with_source(std::io::Error::other(marker));

    assert_eq!(error.to_string(), "Anthropic sign-in failed");
    assert!(!format!("{error:?}").contains(marker));
    assert_eq!(
        std::error::Error::source(&error)
            .expect("original source")
            .to_string(),
        marker
    );
    assert_eq!(error, AnthropicOAuthError::Other);
}

#[derive(Default)]
struct MemoryStore {
    tokens: Mutex<HashMap<String, StoredTokens>>,
    fail_saves: AtomicBool,
}

impl OAuthStore for MemoryStore {
    fn load(&self, reference: &CredentialRef) -> Result<Option<StoredTokens>, AnthropicOAuthError> {
        Ok(self.tokens.lock().unwrap().get(reference.as_str()).cloned())
    }

    fn save(
        &self,
        reference: &CredentialRef,
        tokens: &StoredTokens,
    ) -> Result<(), AnthropicOAuthError> {
        if self.fail_saves.load(Ordering::SeqCst) {
            return Err(AnthropicOAuthError::Other);
        }
        self.tokens
            .lock()
            .unwrap()
            .insert(reference.as_str().to_owned(), tokens.clone());
        Ok(())
    }

    fn remove(&self, reference: &CredentialRef) -> Result<(), AnthropicOAuthError> {
        self.tokens.lock().unwrap().remove(reference.as_str());
        Ok(())
    }
}

fn manager(store: Arc<MemoryStore>, token: Url) -> AnthropicOAuthSessionManager {
    let temp_dir = tempfile::Builder::new()
        .prefix("hull-anthropic-oauth-test-locks-")
        .tempdir()
        .expect("isolated Anthropic OAuth lock root");
    let mut manager = manager_with_lock_root(store, token, temp_dir.path().to_path_buf());
    manager._test_lock_root = Some(Arc::new(temp_dir));
    manager
}

#[tokio::test]
async fn manager_removes_scoped_lock_root_when_dropped() {
    let sessions = manager(
        Arc::new(MemoryStore::default()),
        Url::parse("https://example.invalid/token").expect("token URL"),
    );
    let lock_root = sessions.lock_root.clone();
    let lock = OAuthFileLock::acquire(&lock_root, "anthropic", "cleanup-proof")
        .await
        .expect("create test lock");
    drop(lock);
    assert!(
        std::fs::read_dir(&lock_root)
            .expect("scoped lock root exists")
            .next()
            .is_some()
    );

    drop(sessions);

    assert!(!lock_root.exists(), "scoped lock root is removed on drop");
}

fn manager_with_lock_root(
    store: Arc<MemoryStore>,
    token: Url,
    lock_root: std::path::PathBuf,
) -> AnthropicOAuthSessionManager {
    let client = Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .user_agent(HULL_USER_AGENT)
        .build()
        .expect("fixture HTTP client");
    AnthropicOAuthSessionManager::with_parts_and_lock_root(
        client,
        store,
        Endpoints {
            authorization: Url::parse(AUTHORIZATION_URL).unwrap(),
            token,
        },
        lock_root,
    )
}

fn state_from(attempt: &AnthropicOAuthSignInAttempt) -> String {
    attempt
        .authorization_url()
        .query_pairs()
        .find_map(|(key, value)| (key == "state").then(|| value.into_owned()))
        .unwrap()
}

#[tokio::test]
async fn session_expiry_reports_saved_tokens_without_refreshing() {
    let store = Arc::new(MemoryStore::default());
    let sessions = manager(Arc::clone(&store), Url::parse(TOKEN_URL).unwrap());
    let reference = CredentialRef::from("anthropic-status-test");
    let expiry = unix_now().saturating_add(600);
    store
        .save(
            &reference,
            &StoredTokens {
                access_token: "synthetic-access".to_owned(),
                refresh_token: "synthetic-refresh".to_owned(),
                expires_at: expiry,
                scopes: vec!["user:inference".to_owned()],
            },
        )
        .unwrap();

    assert_eq!(
        sessions.session_expires_at(&reference).await.unwrap(),
        Some(expiry)
    );
}

async fn complete_with_callback(
    sessions: AnthropicOAuthSessionManager,
    attempt: AnthropicOAuthSignInAttempt,
    query: &str,
) -> Result<(), AnthropicOAuthError> {
    let redirect_uri = Url::parse(&attempt.redirect_uri).unwrap();
    let port = redirect_uri.port().unwrap();
    let task = tokio::spawn(async move { sessions.complete_sign_in(attempt).await });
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
async fn begin_sign_in_builds_pkce_authorization_for_localhost_callback() {
    let store = Arc::new(MemoryStore::default());
    let sessions = manager(store, Url::parse(TOKEN_URL).unwrap());
    let attempt = sessions
        .begin_sign_in(CredentialRef::from("anthropic-account-start-flow"))
        .await
        .expect("start sign-in");
    let query: HashMap<_, _> = attempt
        .authorization_url()
        .query_pairs()
        .into_owned()
        .collect();
    assert_eq!(attempt.authorization_url().host_str(), Some("claude.com"));
    assert_eq!(attempt.authorization_url().path(), "/cai/oauth/authorize");
    let redirect = query.get("redirect_uri").expect("redirect URI");
    assert!(redirect.starts_with("http://localhost:"));
    assert!(redirect.ends_with(CALLBACK_PATH));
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
            .is_some_and(|challenge| !challenge.is_empty())
    );
}

#[tokio::test]
async fn callback_rejects_wrong_host_and_ambiguous_content_length() {
    for headers in [
        "Host: example.test:{port}\r\nContent-Length: 0\r\n",
        "Host: localhost:{port}\r\nContent-Length: 0\r\nContent-Length: 0\r\n",
    ] {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let redirect_uri = format!("http://localhost:{port}/callback");
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            parse_callback_request(&mut stream, &redirect_uri).await
        });
        let mut client = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        let request = format!(
            "GET /callback?state=callback-test HTTP/1.1\r\n{}\r\n",
            headers.replace("{port}", &port.to_string())
        );
        client.write_all(request.as_bytes()).await.unwrap();
        assert!(server.await.unwrap().is_err());
    }
}

#[tokio::test]
async fn complete_sign_in_exchanges_bound_callback_and_saves_valid_inference_tokens() {
    let token_listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let token_address = token_listener.local_addr().unwrap();
    let token_url = Url::parse(&format!("http://{token_address}/oauth/token")).unwrap();
    let store = Arc::new(MemoryStore::default());
    let sessions = manager(Arc::clone(&store), token_url);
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
    let expected_state = state.clone();
    let manager_task = tokio::spawn({
        let sessions = sessions.clone();
        async move { sessions.complete_sign_in(attempt).await }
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
}

#[tokio::test]
async fn complete_sign_in_rejects_wrong_state_and_denied_consent() {
    for invalid_query in [
        "code=unused&state=wrong-state",
        "error=access_denied&state={state}",
    ] {
        let store = Arc::new(MemoryStore::default());
        let sessions = manager(Arc::clone(&store), Url::parse(TOKEN_URL).unwrap());
        let reference = CredentialRef::from("anthropic-account-invalid-callback");
        let attempt = sessions.begin_sign_in(reference.clone()).await.unwrap();
        let state = state_from(&attempt);
        let query = invalid_query.replace("{state}", &state);
        assert!(
            complete_with_callback(sessions.clone(), attempt, &query)
                .await
                .is_err()
        );
        assert!(store.load(&reference).unwrap().is_none());
    }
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
    let sessions = manager(Arc::clone(&store), token_url);
    let reference = CredentialRef::from("anthropic-account-missing-scope");
    let attempt = sessions.begin_sign_in(reference.clone()).await.unwrap();
    let state = state_from(&attempt);
    let token_task = tokio::spawn(async move {
        let (mut stream, _) = token_listener.accept().await.unwrap();
        let _ = read_request(&mut stream).await;
        write_response(
            &mut stream,
            r#"{"access_token":"scope-test-access","refresh_token":"scope-test-refresh","expires_in":3600,"token_type":"Bearer","scope":"user:profile"}"#,
        )
        .await;
    });
    assert!(
        complete_with_callback(sessions, attempt, &format!("code=scope-test&state={state}"),)
            .await
            .is_err()
    );
    token_task.await.unwrap();
    assert!(store.load(&reference).unwrap().is_none());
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
    let sessions = manager(Arc::clone(&store), token_url);
    let token_task = tokio::spawn(async move {
        let (mut stream, _) = token_listener.accept().await.unwrap();
        let request = read_request(&mut stream).await;
        let request = String::from_utf8_lossy(&request).to_ascii_lowercase();
        assert!(request.contains("anthropic-beta: oauth-2025-04-20"));
        assert!(request.contains("grant_type\":\"refresh_token\""));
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
async fn refresh_waiter_uses_keychain_tokens_rotated_by_another_process() {
    use super::super::oauth_file_lock::OAuthFileLock;

    let root = tempfile::tempdir().unwrap();
    let reference = CredentialRef::from("anthropic-cross-process-refresh-test");
    let store = Arc::new(MemoryStore::default());
    store
        .save(
            &reference,
            &StoredTokens {
                access_token: "stale-access-test".to_owned(),
                refresh_token: "stale-refresh-test".to_owned(),
                expires_at: 1,
                scopes: vec!["user:inference".to_owned()],
            },
        )
        .unwrap();
    let no_network = Url::parse("http://127.0.0.1:1/oauth/token").unwrap();
    let sessions =
        manager_with_lock_root(Arc::clone(&store), no_network, root.path().to_path_buf());
    let process_a_lock = OAuthFileLock::acquire(root.path(), "anthropic", reference.as_str())
        .await
        .unwrap();
    let (started_tx, started_rx) = tokio::sync::oneshot::channel();
    let waiting_sessions = sessions.clone();
    let waiting_reference = reference.clone();
    let waiter = tokio::spawn(async move {
        started_tx.send(()).unwrap();
        waiting_sessions
            .valid_access_token(&waiting_reference)
            .await
    });
    started_rx.await.unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(30)).await;
    assert!(
        !waiter.is_finished(),
        "refresh waits for the other process lock"
    );

    store
        .save(
            &reference,
            &StoredTokens {
                access_token: "rotated-access-test".to_owned(),
                refresh_token: "rotated-refresh-test".to_owned(),
                expires_at: unix_now().saturating_add(3600),
                scopes: vec!["user:inference".to_owned()],
            },
        )
        .unwrap();
    drop(process_a_lock);

    let access_token = waiter.await.unwrap().unwrap();
    assert_eq!(access_token.expose(), "rotated-access-test");
}

#[tokio::test]
async fn refresh_persistence_failure_keeps_the_previous_token_set() {
    let token_listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let token_url = Url::parse(&format!(
        "http://{}/oauth/token",
        token_listener.local_addr().unwrap()
    ))
    .unwrap();
    let store = Arc::new(MemoryStore::default());
    let reference = CredentialRef::from("anthropic-account-refresh-save-failure");
    store
        .save(
            &reference,
            &StoredTokens {
                access_token: "previous-access-test".to_owned(),
                refresh_token: "previous-refresh-test".to_owned(),
                expires_at: 1,
                scopes: vec!["user:inference".to_owned()],
            },
        )
        .unwrap();
    store.fail_saves.store(true, Ordering::SeqCst);
    let sessions = manager(Arc::clone(&store), token_url);
    let token_task = tokio::spawn(async move {
        let (mut stream, _) = token_listener.accept().await.unwrap();
        let _ = read_request(&mut stream).await;
        write_response(
            &mut stream,
            r#"{"access_token":"rotated-access-test","refresh_token":"rotated-refresh-test","expires_in":3600,"token_type":"Bearer"}"#,
        )
        .await;
    });
    assert!(sessions.valid_access_token(&reference).await.is_err());
    token_task.await.unwrap();
    let saved = store.load(&reference).unwrap().unwrap();
    assert_eq!(saved.access_token, "previous-access-test");
    assert_eq!(saved.refresh_token, "previous-refresh-test");
}

#[tokio::test]
async fn refresh_rotation_survives_cancellation_of_the_waiting_provider_call() {
    let token_listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let token_url = Url::parse(&format!(
        "http://{}/oauth/token",
        token_listener.local_addr().unwrap()
    ))
    .unwrap();
    let store = Arc::new(MemoryStore::default());
    let reference = CredentialRef::from("anthropic-account-cancelled-refresh");
    store
        .save(
            &reference,
            &StoredTokens {
                access_token: "before-refresh-test".to_owned(),
                refresh_token: "before-refresh-token-test".to_owned(),
                expires_at: 1,
                scopes: vec!["user:inference".to_owned()],
            },
        )
        .unwrap();
    let sessions = manager(Arc::clone(&store), token_url);
    let (received_tx, received_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = tokio::sync::oneshot::channel();
    let token_task = tokio::spawn(async move {
        let (mut stream, _) = token_listener.accept().await.unwrap();
        let _ = read_request(&mut stream).await;
        received_tx.send(()).unwrap();
        release_rx.await.unwrap();
        write_response(
            &mut stream,
            r#"{"access_token":"after-refresh-test","refresh_token":"after-refresh-token-test","expires_in":3600,"token_type":"Bearer"}"#,
        )
        .await;
    });
    let caller = tokio::spawn({
        let sessions = sessions.clone();
        let reference = reference.clone();
        async move { sessions.valid_access_token(&reference).await }
    });
    received_rx.await.unwrap();
    caller.abort();
    assert!(matches!(caller.await, Err(error) if error.is_cancelled()));
    release_tx.send(()).unwrap();
    token_task.await.unwrap();
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            if store
                .load(&reference)
                .unwrap()
                .is_some_and(|tokens| tokens.access_token == "after-refresh-test")
            {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("background refresh persists rotated credentials");
    let saved = store.load(&reference).unwrap().unwrap();
    assert_eq!(saved.refresh_token, "after-refresh-token-test");
}

#[tokio::test]
async fn sign_out_invalidates_a_pending_authorization_attempt() {
    let store = Arc::new(MemoryStore::default());
    let sessions = manager(store.clone(), Url::parse(TOKEN_URL).unwrap());
    let reference = CredentialRef::from("anthropic-account-stale-flow");
    let attempt = sessions.begin_sign_in(reference.clone()).await.unwrap();
    sessions.sign_out(&reference).await.unwrap();
    let query: HashMap<_, _> = attempt
        .authorization_url()
        .query_pairs()
        .into_owned()
        .collect();
    let state = query.get("state").unwrap();
    let redirect = Url::parse(query.get("redirect_uri").unwrap()).unwrap();
    let port = redirect.port().unwrap();
    let manager_task = tokio::spawn({
        let sessions = sessions.clone();
        async move { sessions.complete_sign_in(attempt).await }
    });
    let mut callback = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    let request = format!(
        "GET /callback?code=unused&state={state} HTTP/1.1\r\nHost: localhost:{port}\r\nContent-Length: 0\r\n\r\n"
    );
    callback.write_all(request.as_bytes()).await.unwrap();
    let mut response = Vec::new();
    callback.read_to_end(&mut response).await.unwrap();
    assert!(manager_task.await.unwrap().is_err());
    assert!(store.load(&reference).unwrap().is_none());
}

#[tokio::test]
async fn cached_token_without_inference_scope_is_rejected() {
    let store = Arc::new(MemoryStore::default());
    let reference = CredentialRef::from("anthropic-account-wrong-scope");
    store
        .save(
            &reference,
            &StoredTokens {
                access_token: "access-without-scope-test".to_owned(),
                refresh_token: "refresh-without-scope-test".to_owned(),
                expires_at: unix_now() + 3600,
                scopes: vec!["user:profile".to_owned()],
            },
        )
        .unwrap();
    let sessions = manager(store, Url::parse(TOKEN_URL).unwrap());
    assert!(sessions.valid_access_token(&reference).await.is_err());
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
    let sessions = Arc::new(manager(store, Url::parse(TOKEN_URL).unwrap()));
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
        crate::RouteCapabilities {
            required: [crate::Capability::Streaming].into_iter().collect(),
            available: [crate::Capability::Streaming, crate::Capability::ToolCalls]
                .into_iter()
                .collect(),
        },
    );
    let request = crate::ProviderRequest::new(
        hull_core::RunId::new(),
        hull_core::AttemptId::new(),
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
    assert_oauth_request(&captured);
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

fn assert_oauth_request(captured: &str) {
    let lower = captured.to_ascii_lowercase();
    assert!(lower.starts_with("post /v1/messages?beta=true http/1.1"));
    assert!(lower.contains("authorization: bearer adapter-access-test"));
    assert!(lower.contains("user-agent: hull/"));
    assert!(lower.contains("anthropic-beta: claude-code-20250219,oauth-2025-04-20"));
    assert!(!lower.contains("x-api-key:"));
    let body = captured.split_once("\r\n\r\n").unwrap().1;
    let body: serde_json::Value = serde_json::from_str(body).unwrap();
    assert_eq!(
        body["system"][0]["text"],
        "You are a Claude agent, built on Anthropic's Claude Agent SDK."
    );
    assert_eq!(body["system"][1]["text"], "Hull system instructions");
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
    let entry = store.entry(&reference).unwrap();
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
    let sessions = AnthropicOAuthSessionManager::with_parts(client, store, Endpoints::production());

    let Err(error) = sessions.valid_access_token(&reference).await else {
        panic!("Keychain denial must reach the caller");
    };
    assert!(error.is_keychain_denied());
    assert_eq!(error.to_string(), "Anthropic sign-in failed");
    assert!(!format!("{error:?}").contains("private platform detail"));
}

#[tokio::test]
async fn valid_access_token_does_not_classify_generic_keyring_failure_as_denial() {
    let backend: Arc<CredentialStore> = mock::Store::new().unwrap();
    let reference = CredentialRef::from("anthropic-keyring-failure-test");
    let entry = backend
        .build(KEYCHAIN_SERVICE, reference.as_str(), None)
        .unwrap();
    entry
        .as_any()
        .downcast_ref::<mock::Cred>()
        .unwrap()
        .set_error(keyring_core::error::Error::PlatformFailure(Box::new(
            std::io::Error::other("private platform detail"),
        )));

    let store = Arc::new(KeychainAnthropicOAuthStore::with_store(backend));
    let client = Client::builder().build().unwrap();
    let sessions = AnthropicOAuthSessionManager::with_parts(client, store, Endpoints::production());

    let Err(error) = sessions.valid_access_token(&reference).await else {
        panic!("generic Keychain failure must be returned");
    };
    assert!(!error.is_keychain_denied());
    assert_eq!(error.to_string(), "Anthropic sign-in failed");
    assert!(!format!("{error:?}").contains("private platform detail"));
}
