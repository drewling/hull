use super::*;
use futures_util::StreamExt;
use std::collections::HashMap;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};

fn file_store() -> Arc<FileAnthropicOAuthStore> {
    Arc::new(FileAnthropicOAuthStore::new(
        &tempfile::tempdir().expect("scratch data dir").keep(),
    ))
}

impl FileAnthropicOAuthStore {
    fn save(&self, reference: &CredentialRef, tokens: &StoredTokens) -> Result<(), OAuthError> {
        self.file.save(reference.as_str(), tokens)
    }

    fn remove(&self, reference: &CredentialRef) -> Result<(), OAuthError> {
        self.file.remove(reference.as_str())
    }
}

fn manager(store: Arc<FileAnthropicOAuthStore>, token: Url) -> AnthropicOAuthSessionManager {
    let client = Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .user_agent(HULL_USER_AGENT)
        .build()
        .expect("fixture HTTP client");
    AnthropicOAuthSessionManager {
        client,
        store: (*store).clone(),
        endpoints: Endpoints {
            authorization: Url::parse(AUTHORIZATION_URL).expect("authorization endpoint"),
            token,
        },
    }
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
    let store = file_store();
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
    let store = file_store();
    let sessions = manager(Arc::clone(&store), Url::parse(TOKEN_URL).unwrap());
    let reference = CredentialRef::from("anthropic-account-invalid-callback");
    let attempt = sessions.begin_sign_in(reference.clone()).await.unwrap();
    assert!(matches!(
        complete_with_callback(sessions.clone(), attempt, "code=unused&state=wrong-state").await,
        Err(OAuthError::StateMismatch)
    ));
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

const FIXTURE_SCOPES: &str = "org:create_api_key user:profile user:inference user:sessions:claude_code user:mcp_servers user:file_upload";

async fn token_endpoint() -> (TcpListener, Url) {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let url = Url::parse(&format!(
        "http://{}/oauth/token",
        listener.local_addr().unwrap()
    ))
    .unwrap();
    (listener, url)
}

fn attempt_state(attempt: &AnthropicOAuthSignInAttempt) -> String {
    attempt
        .authorization_url()
        .query_pairs()
        .find_map(|(key, value)| (key == "state").then(|| value.into_owned()))
        .unwrap()
}

#[tokio::test]
async fn a_pasted_code_completes_sign_in_when_the_callback_never_arrives() {
    let (token_listener, token_url) = token_endpoint().await;
    let store = file_store();
    let sessions = manager(Arc::clone(&store), token_url);
    let reference = CredentialRef::from("anthropic-account-pasted-code");
    let attempt = sessions.begin_sign_in(reference.clone()).await.unwrap();
    let state = attempt_state(&attempt);
    let sender = attempt.code_sender();
    let port = Url::parse(&attempt.redirect_uri).unwrap().port().unwrap();
    let task = tokio::spawn({
        let sessions = sessions.clone();
        async move { sessions.complete_sign_in(attempt, None).await }
    });
    let token_task = tokio::spawn(async move {
        let (mut stream, _) = token_listener.accept().await.unwrap();
        let request = read_request(&mut stream).await;
        let request = String::from_utf8_lossy(&request);
        let body: serde_json::Value =
            serde_json::from_str(request.split_once("\r\n\r\n").unwrap().1).unwrap();
        assert_eq!(body["code"], "pasted-code-test");
        assert_eq!(
            body["redirect_uri"],
            format!("http://localhost:{port}/callback")
        );
        let body = format!(
            r#"{{"access_token":"access-pasted-test","refresh_token":"refresh-pasted-test","expires_in":3600,"token_type":"Bearer","scope":"{FIXTURE_SCOPES}"}}"#
        );
        write_response(&mut stream, &body).await;
        body
    });
    assert!(sender.submit(format!("pasted-code-test#{state}")));
    assert!(
        !sender.submit(format!("second-code#{state}")),
        "one code per attempt"
    );
    task.await
        .unwrap()
        .expect("sign-in completes without the callback");
    token_task.await.unwrap();
    let saved = store.load(&reference).unwrap().expect("saved credential");
    assert_eq!(saved.access_token, "access-pasted-test");
    assert!(
        TcpStream::connect(("127.0.0.1", port)).await.is_err(),
        "listener is closed"
    );
}

#[tokio::test]
async fn a_pasted_code_for_another_attempt_is_rejected_without_an_exchange() {
    let store = file_store();
    // Nothing listens at the token endpoint: an exchange attempt would fail differently.
    let sessions = manager(
        Arc::clone(&store),
        Url::parse("http://127.0.0.1:9/token").unwrap(),
    );
    let reference = CredentialRef::from("anthropic-account-pasted-mismatch");
    let attempt = sessions.begin_sign_in(reference.clone()).await.unwrap();
    assert!(
        attempt
            .code_sender()
            .submit("code-test#some-other-state".to_owned())
    );
    assert!(matches!(
        sessions.complete_sign_in(attempt, None).await,
        Err(OAuthError::StateMismatch)
    ));
    assert!(store.load(&reference).unwrap().is_none());
}

#[tokio::test]
async fn a_refused_code_exchange_is_reported_as_refused_and_saves_nothing() {
    let (token_listener, token_url) = token_endpoint().await;
    let store = file_store();
    let sessions = manager(Arc::clone(&store), token_url);
    let reference = CredentialRef::from("anthropic-account-refused");
    let attempt = sessions.begin_sign_in(reference.clone()).await.unwrap();
    let state = attempt_state(&attempt);
    assert!(
        attempt
            .code_sender()
            .submit(format!("expired-code#{state}"))
    );
    tokio::spawn(async move {
        let (mut stream, _) = token_listener.accept().await.unwrap();
        read_request(&mut stream).await;
        let body = r#"{"error":"invalid_grant"}"#;
        let response = format!(
            "HTTP/1.1 400 Bad Request\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
            body.len()
        );
        stream.write_all(response.as_bytes()).await.unwrap();
    });
    let error = sessions.complete_sign_in(attempt, None).await.unwrap_err();
    assert!(error.is_exchange_refused());
    assert!(!format!("{error:?} {error}").contains("expired-code"));
    assert!(store.load(&reference).unwrap().is_none());
}

#[test]
fn pasted_text_is_read_as_code_and_state_or_as_the_redirect_address() {
    assert_eq!(pasted_authorization_code(" abc#st ", "st").unwrap(), "abc");
    assert_eq!(
        pasted_authorization_code("http://localhost:1/callback?code=abc&state=st", "st").unwrap(),
        "abc"
    );
    assert!(matches!(
        pasted_authorization_code("abc#other", "st"),
        Err(OAuthError::StateMismatch)
    ));
    assert!(matches!(
        pasted_authorization_code("http://localhost:1/callback?code=abc&state=other", "st"),
        Err(OAuthError::StateMismatch)
    ));
    assert!(matches!(
        pasted_authorization_code(
            "http://localhost:1/callback?error=access_denied&state=st",
            "st"
        ),
        Err(OAuthError::UserCancelled)
    ));
    for unusable in [
        "",
        "   ",
        "abc",
        "abc#",
        "#st",
        "http://localhost:1/callback?state=st",
    ] {
        assert!(
            matches!(
                pasted_authorization_code(unusable, "st"),
                Err(OAuthError::InvalidPastedCode)
            ),
            "{unusable:?}"
        );
    }
}

#[tokio::test]
async fn cancelling_reauthentication_preserves_the_existing_session() {
    let store = file_store();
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
    let sessions = manager(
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
    let store = file_store();
    let sessions = manager(Arc::clone(&store), token_url);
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
async fn refresh_uses_oauth_beta_and_retains_unrotated_refresh_token() {
    let token_listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let token_address = token_listener.local_addr().unwrap();
    let token_url = Url::parse(&format!("http://{token_address}/oauth/token")).unwrap();
    let store = file_store();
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
async fn concurrent_refreshes_spend_the_rotating_token_once_and_leave_it_on_disk() {
    let token_listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let token_url = Url::parse(&format!(
        "http://{}/oauth/token",
        token_listener.local_addr().unwrap()
    ))
    .unwrap();
    let requests = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counted = Arc::clone(&requests);
    let server = tokio::spawn(async move {
        loop {
            let (mut stream, _) = token_listener.accept().await.unwrap();
            let _ = read_request(&mut stream).await;
            counted.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let body = r#"{"access_token":"rotated-access-test","refresh_token":"rotated-refresh-test","expires_in":3600,"token_type":"Bearer"}"#;
            write_response(&mut stream, body).await;
        }
    });
    let store = file_store();
    let reference = CredentialRef::from("anthropic-account-concurrent-refresh");
    store
        .save(
            &reference,
            &StoredTokens {
                access_token: "old-access-test".to_owned(),
                refresh_token: "old-refresh-test".to_owned(),
                expires_at: 1,
                scopes: vec!["user:inference".to_owned()],
            },
        )
        .unwrap();
    let first = manager(Arc::clone(&store), token_url.clone());
    let second = manager(Arc::clone(&store), token_url);

    let (first, second) = tokio::join!(
        first.valid_access_token(&reference),
        second.valid_access_token(&reference)
    );

    assert_eq!(first.unwrap().expose(), "rotated-access-test");
    assert_eq!(second.unwrap().expose(), "rotated-access-test");
    assert_eq!(requests.load(std::sync::atomic::Ordering::SeqCst), 1);
    let saved = store.load(&reference).unwrap().unwrap();
    assert_eq!(saved.refresh_token, "rotated-refresh-test");
    server.abort();
}

#[tokio::test]
async fn subscription_catalog_uses_bearer_and_returns_all_account_pages() {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let store = file_store();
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
    let sessions = manager(store, Url::parse("http://127.0.0.1:1/token").unwrap());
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
        let store = file_store();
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
        let sessions = manager(store, Url::parse("http://127.0.0.1:1/token").unwrap());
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
async fn catalog_marks_oauth_refresh_responses_with_their_origin() {
    for status in [400, 403, 503] {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let token_url = Url::parse(&format!(
            "http://{}/oauth/token",
            listener.local_addr().unwrap()
        ))
        .unwrap();
        let store = file_store();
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
        let sessions = manager(store, token_url);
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
        let error = result.unwrap_err();
        assert!(matches!(
            &error,
            crate::ProviderError::HttpResponse { status: actual, message, .. }
                if *actual == status && message.as_deref() == (status == 400).then_some("invalid_grant")
        ));
        assert!(error.is_oauth_refresh_error());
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
    let store = file_store();
    let reference = CredentialRef::from("synthetic-superseded-operation");
    let existing = StoredTokens {
        access_token: "current-synthetic-access".into(),
        refresh_token: "current-synthetic-refresh".into(),
        expires_at: unix_now() + 3600,
        scopes: vec!["user:inference".into()],
    };
    store.save(&reference, &existing).unwrap();
    let sessions = manager(store.clone(), token_url);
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
    let store = file_store();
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
    let sessions = manager(store, Url::parse(TOKEN_URL).unwrap());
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
fn file_store_round_trips_subscription_tokens_and_debug_is_redacted() {
    let data_dir = tempfile::tempdir().unwrap();
    let reference = CredentialRef::from("account-file-store-test");
    let store = FileAnthropicOAuthStore::new(data_dir.path());
    assert!(store.load(&reference).unwrap().is_none());
    let tokens = StoredTokens {
        access_token: "hidden-access-value".to_owned(),
        refresh_token: "hidden-refresh-value".to_owned(),
        expires_at: unix_now() + 3600,
        scopes: vec!["user:inference".to_owned()],
    };
    store.save(&reference, &tokens).unwrap();
    assert_eq!(
        store.load(&reference).unwrap().unwrap().access_token,
        "hidden-access-value"
    );
    assert!(!format!("{tokens:?}").contains("hidden-access-value"));
    assert!(!format!("{store:?}").contains("hidden-access-value"));
    store.remove(&reference).unwrap();
    store.remove(&reference).unwrap();
    assert!(store.load(&reference).unwrap().is_none());
}
