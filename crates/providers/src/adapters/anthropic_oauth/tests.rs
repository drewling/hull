use super::*;
use crate::adapters::tests::http::{body as sent_body, ok, redirect, reply, serve};
use futures_util::StreamExt;
use std::collections::HashMap;

fn file_store() -> Arc<FileAnthropicOAuthStore> {
    Arc::new(FileAnthropicOAuthStore::new(
        &tempfile::tempdir().expect("scratch data dir").keep(),
    ))
}

impl FileAnthropicOAuthStore {
    fn save(&self, reference: &CredentialRef, tokens: &StoredTokens) -> Result<(), OAuthError> {
        self.file.save(reference.as_str(), tokens)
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
) -> (Result<(), OAuthError>, String) {
    let port = port(&attempt);
    let task = tokio::spawn(async move { sessions.complete_sign_in(attempt, None).await });
    let page = redirect(port, "localhost", query).await;
    (task.await.unwrap(), page)
}

fn port(attempt: &AnthropicOAuthSignInAttempt) -> u16 {
    Url::parse(&attempt.redirect_uri).unwrap().port().unwrap()
}

fn query(attempt: &AnthropicOAuthSignInAttempt) -> HashMap<String, String> {
    let url = attempt.authorization_url();
    url.query_pairs().into_owned().collect()
}

fn stored(access: &str, refresh: &str, expires_at: u64) -> StoredTokens {
    StoredTokens {
        access_token: access.to_owned(),
        refresh_token: refresh.to_owned(),
        expires_at,
        scopes: vec!["user:inference".to_owned()],
    }
}

/// A token endpoint that answers one exchange with `response`.
fn token_endpoint(response: String) -> (Url, std::thread::JoinHandle<Vec<String>>) {
    let (url, server) = serve(vec![response]);
    (Url::parse(&format!("{url}/oauth/token")).unwrap(), server)
}

fn unused_endpoint() -> Url {
    Url::parse("http://127.0.0.1:9/token").unwrap()
}

/// A token response granting every scope Hull asks for.
fn grant(access: &str, refresh: &str) -> String {
    format!(
        r#"{{"access_token":"{access}","refresh_token":"{refresh}","expires_in":3600,"token_type":"Bearer","scope":"org:create_api_key user:profile user:inference user:sessions:claude_code user:mcp_servers user:file_upload"}}"#
    )
}

#[tokio::test]
async fn complete_sign_in_exchanges_bound_callback_and_saves_valid_inference_tokens() {
    let response = grant("access-live-test", "refresh-live-test");
    let (token_url, token_server) = token_endpoint(ok(&response));
    let store = file_store();
    let sessions = manager(Arc::clone(&store), token_url);
    let reference = CredentialRef::from("anthropic-account-complete-flow");
    let attempt = sessions.begin_sign_in(reference.clone()).await.unwrap();
    let query = query(&attempt);
    let state = query.get("state").unwrap().clone();
    let redirect_uri = Url::parse(query.get("redirect_uri").unwrap()).unwrap();
    assert_eq!(attempt.authorization_url().host_str(), Some("claude.com"));
    assert_eq!(attempt.authorization_url().path(), "/cai/oauth/authorize");
    assert!(redirect_uri.path().ends_with(CALLBACK_PATH));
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
    let port = port(&attempt);
    let (result, page) = complete_with_callback(
        sessions.clone(),
        attempt,
        &format!("code=code-test&state={state}"),
    )
    .await;
    result.expect("complete sign-in");
    assert!(page.starts_with("HTTP/1.1 200 OK"));
    let request = token_server.join().unwrap().remove(0);
    let headers = request.to_ascii_lowercase();
    assert!(headers.contains("content-type: application/json"));
    assert!(headers.contains("user-agent: hull/"));
    assert!(!headers.contains("anthropic-beta:"));
    let body = sent_body(&request);
    assert_eq!(body["grant_type"], "authorization_code");
    assert_eq!(body["code"], "code-test");
    assert_eq!(body["client_id"], CLIENT_ID);
    assert_eq!(
        body["redirect_uri"],
        format!("http://localhost:{port}/callback")
    );
    assert_eq!(body["state"], state);
    assert!(
        body["code_verifier"]
            .as_str()
            .is_some_and(|verifier| (43..=128).contains(&verifier.len()))
    );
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
    let sessions = manager(Arc::clone(&store), unused_endpoint());
    let reference = CredentialRef::from("anthropic-account-invalid-callback");
    let attempt = sessions.begin_sign_in(reference.clone()).await.unwrap();
    let wrong = "code=unused&state=wrong-state";
    let (result, _) = complete_with_callback(sessions.clone(), attempt, wrong).await;
    assert!(matches!(result, Err(OAuthError::StateMismatch)));
    assert!(store.load(&reference).unwrap().is_none());

    let attempt = sessions.begin_sign_in(reference.clone()).await.unwrap();
    sessions.sign_out(&reference, None).await.unwrap();
    let late = format!("code=unused&state={}", attempt.state);
    let (result, _) = complete_with_callback(sessions, attempt, &late).await;
    assert!(result.is_err());
    assert!(store.load(&reference).unwrap().is_none());
}

#[tokio::test]
async fn a_pasted_code_completes_sign_in_when_the_callback_never_arrives() {
    let response = grant("access-pasted-test", "refresh-pasted-test");
    let (token_url, token_server) = token_endpoint(ok(&response));
    let store = file_store();
    let sessions = manager(Arc::clone(&store), token_url);
    let reference = CredentialRef::from("anthropic-account-pasted-code");
    let attempt = sessions.begin_sign_in(reference.clone()).await.unwrap();
    let state = attempt.state.clone();
    let sender = attempt.code_sender();
    let port = port(&attempt);
    let task = tokio::spawn({
        let sessions = sessions.clone();
        async move { sessions.complete_sign_in(attempt, None).await }
    });
    assert!(sender.submit(format!("pasted-code-test#{state}")));
    assert!(
        !sender.submit(format!("second-code#{state}")),
        "one code per attempt"
    );
    task.await
        .unwrap()
        .expect("sign-in completes without the callback");
    let body = sent_body(&token_server.join().unwrap()[0]);
    assert_eq!(body["code"], "pasted-code-test");
    assert_eq!(
        body["redirect_uri"],
        format!("http://localhost:{port}/callback")
    );
    let saved = store.load(&reference).unwrap().expect("saved credential");
    assert_eq!(saved.access_token, "access-pasted-test");
    assert!(
        tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .is_err(),
        "listener is closed"
    );
}

#[tokio::test]
async fn a_pasted_code_for_another_attempt_is_rejected_without_an_exchange() {
    let store = file_store();
    // Nothing listens at the token endpoint: an exchange attempt would fail differently.
    let sessions = manager(Arc::clone(&store), unused_endpoint());
    let reference = CredentialRef::from("anthropic-account-pasted-mismatch");
    let attempt = sessions.begin_sign_in(reference.clone()).await.unwrap();
    let pasted = "code-test#some-other-state".to_owned();
    assert!(attempt.code_sender().submit(pasted));
    assert!(matches!(
        sessions.complete_sign_in(attempt, None).await,
        Err(OAuthError::StateMismatch)
    ));
    assert!(store.load(&reference).unwrap().is_none());
}

#[tokio::test]
async fn cancelling_reauthentication_preserves_the_existing_session() {
    let store = file_store();
    let reference = CredentialRef::from("anthropic-account-cancelled");
    let existing = stored("old-access-test", "old-refresh-test", unix_now() + 3600);
    store.save(&reference, &existing).expect("save session");
    let sessions = manager(Arc::clone(&store), unused_endpoint());
    let attempt = sessions.begin_sign_in(reference.clone()).await.unwrap();
    let denied = format!("error=access_denied&state={}", attempt.state);
    let (result, _) = complete_with_callback(sessions, attempt, &denied).await;
    assert!(matches!(result, Err(OAuthError::UserCancelled)));
    let saved = store.load(&reference).unwrap().expect("session remains");
    assert_eq!(saved.access_token, "old-access-test");
    assert_eq!(saved.refresh_token, "old-refresh-test");
}

#[tokio::test]
async fn complete_sign_in_rejects_a_response_without_inference_scope() {
    let response = r#"{"access_token":"scope-test-access","refresh_token":"scope-test-refresh","expires_in":3600,"token_type":"Bearer","scope":"user:profile"}"#;
    let (token_url, token_server) = token_endpoint(ok(response));
    let store = file_store();
    let sessions = manager(Arc::clone(&store), token_url);
    let reference = CredentialRef::from("anthropic-account-missing-scope");
    let attempt = sessions.begin_sign_in(reference.clone()).await.unwrap();
    let callback = format!("code=scope-test&state={}", attempt.state);
    let (result, _) = complete_with_callback(sessions, attempt, &callback).await;
    assert!(result.is_err());
    token_server.join().unwrap();
    assert!(store.load(&reference).unwrap().is_none());
}

#[tokio::test]
async fn refresh_uses_oauth_beta_and_retains_unrotated_refresh_token() {
    let response =
        r#"{"access_token":"refreshed-access-test","expires_in":3600,"token_type":"Bearer"}"#;
    let (token_url, token_server) = token_endpoint(ok(response));
    let store = file_store();
    let reference = CredentialRef::from("anthropic-account-refresh-flow");
    let expired = stored("old-access-test", "retained-refresh-test", 1);
    store.save(&reference, &expired).unwrap();
    let sessions = manager(Arc::clone(&store), token_url);
    let token = sessions.valid_access_token(&reference).await.unwrap();
    assert_eq!(token.expose(), "refreshed-access-test");
    let request = token_server.join().unwrap().remove(0).to_ascii_lowercase();
    assert!(request.contains("anthropic-beta: oauth-2025-04-20"));
    assert!(request.contains("grant_type\":\"refresh_token\""));
    assert!(request.contains(&format!("\"scope\":\"{REFRESH_SCOPE}\"")));
    let saved = store.load(&reference).unwrap().unwrap();
    assert_eq!(saved.access_token, "refreshed-access-test");
    assert_eq!(saved.refresh_token, "retained-refresh-test");
}

#[tokio::test]
async fn concurrent_refreshes_spend_the_rotating_token_once_and_leave_it_on_disk() {
    // A second exchange would be refused: the endpoint answers only one.
    let response = grant("rotated-access-test", "rotated-refresh-test");
    let (token_url, server) = token_endpoint(ok(&response));
    let store = file_store();
    let reference = CredentialRef::from("anthropic-account-concurrent-refresh");
    let expired = stored("old-access-test", "old-refresh-test", 1);
    store.save(&reference, &expired).unwrap();
    let first = manager(Arc::clone(&store), token_url.clone());
    let second = manager(Arc::clone(&store), token_url);

    let (first, second) = tokio::join!(
        first.valid_access_token(&reference),
        second.valid_access_token(&reference)
    );

    assert_eq!(first.unwrap().expose(), "rotated-access-test");
    assert_eq!(second.unwrap().expose(), "rotated-access-test");
    assert_eq!(server.join().unwrap().len(), 1);
    let saved = store.load(&reference).unwrap().unwrap();
    assert_eq!(saved.refresh_token, "rotated-refresh-test");
}

fn subscription(
    sessions: AnthropicOAuthSessionManager,
    endpoint: &str,
    reference: CredentialRef,
) -> (super::super::AnthropicAdapter, crate::Route) {
    let adapter = super::super::AnthropicAdapter::with_subscription_oauth_base_url(
        crate::ProviderId::from("anthropic"),
        endpoint,
        Arc::new(sessions),
    );
    let route = crate::Route::new(
        crate::RouteId::from("synthetic"),
        crate::ProviderId::from("anthropic"),
        endpoint,
        "claude-test-model",
        Some(reference),
    );
    (adapter, route)
}

#[tokio::test]
async fn subscription_catalog_uses_bearer_and_returns_all_account_pages() {
    let (endpoint, server) = serve(vec![
        ok(r#"{"data":[{"id":"model-first"}],"has_more":true,"last_id":"model-first"}"#),
        ok(r#"{"data":[{"id":"model-second"}],"has_more":false}"#),
    ]);
    let store = file_store();
    let reference = CredentialRef::from("synthetic-catalog-account");
    let live = stored("synthetic-access", "synthetic-refresh", unix_now() + 3600);
    store.save(&reference, &live).unwrap();
    let (adapter, route) = subscription(manager(store, unused_endpoint()), &endpoint, reference);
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
    let requests = server.join().unwrap();
    for request in &requests {
        let request = request.to_ascii_lowercase();
        assert!(request.starts_with("get /v1/models?beta=true&limit=1000"));
        assert!(request.contains("authorization: bearer synthetic-access"));
        assert!(request.contains("anthropic-beta: oauth-2025-04-20"));
    }
    assert!(requests[1].contains("after_id=model-first"));
}

#[tokio::test]
async fn catalog_marks_oauth_refresh_responses_with_their_origin() {
    // Zero closes the token connection without a reply, as a network change does.
    for status in [400, 403, 503, 0, 200] {
        let body = match status {
            400 => r#"{"error":"invalid_grant"}"#,
            403 => r#"{"error":"synthetic-secret-must-not-leak"}"#,
            200 => "<html>Sign in to this network</html>",
            _ => "",
        };
        let response = if status == 0 {
            String::new()
        } else {
            reply(&format!("{status} Test"), "", body)
        };
        let (token_url, server) = token_endpoint(response);
        let store = file_store();
        let reference = CredentialRef::from("synthetic-catalog-refresh");
        let expired = stored("expired-synthetic", "synthetic", 1);
        store.save(&reference, &expired).unwrap();
        let sessions = manager(store, token_url);
        let (adapter, route) = subscription(sessions, "http://127.0.0.1:12345", reference);
        let result = crate::Provider::list_models(
            &adapter,
            &route,
            tokio_util::sync::CancellationToken::new(),
        )
        .await;
        server.join().unwrap();
        let error = result.unwrap_err();
        // An unreachable or broken token endpoint is retried; it never judged the sign-in.
        if matches!(status, 503 | 0 | 200) {
            assert_eq!(error.failure_kind(), crate::FailureKind::Transient);
            assert!(!error.is_oauth_refresh_error());
            continue;
        }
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
    let response = grant("rejected-synthetic", "rejected-refresh");
    let (token_url, server) = token_endpoint(ok(&response));
    let store = file_store();
    let reference = CredentialRef::from("synthetic-superseded-operation");
    let existing = stored(
        "current-synthetic-access",
        "current-synthetic-refresh",
        unix_now() + 3600,
    );
    store.save(&reference, &existing).unwrap();
    let sessions = manager(store.clone(), token_url);
    let attempt = sessions.begin_sign_in(reference.clone()).await.unwrap();
    let (port, state) = (port(&attempt), attempt.state.clone());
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
    redirect(port, "localhost", &format!("code=synthetic&state={state}")).await;
    assert!(completion.await.unwrap().is_err());
    server.join().unwrap();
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
    let headers = "content-type: text/event-stream\r\nanthropic-ratelimit-requests-limit: 50\r\nanthropic-ratelimit-requests-remaining: 10\r\nanthropic-ratelimit-requests-reset: 2026-10-24T10:00:00Z\r\nanthropic-ratelimit-tokens-limit: 1500\r\nanthropic-ratelimit-tokens-remaining: 500\r\nanthropic-ratelimit-input-tokens-limit: 1000\r\nanthropic-ratelimit-input-tokens-remaining: 600\r\nanthropic-ratelimit-output-tokens-limit: 300\r\nanthropic-ratelimit-output-tokens-remaining: 300\r\n";
    let (endpoint, server) = serve(vec![reply("200 OK", headers, "")]);
    let store = file_store();
    let reference = CredentialRef::from("anthropic-account-provider-request");
    let live = stored(
        "adapter-access-test",
        "adapter-refresh-test",
        unix_now() + 3600,
    );
    store.save(&reference, &live).unwrap();
    let (adapter, route) = subscription(manager(store, unused_endpoint()), &endpoint, reference);
    let request = crate::ProviderRequest::new(
        route,
        vec![
            hull_core::Message::from_text(hull_core::Role::System, "Hull system instructions"),
            hull_core::Message::from_text(hull_core::Role::User, "hello"),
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
    // The parsed fractions are covered in rate_limit.rs; this checks each window is emitted.
    let windows: Vec<_> = events
        .iter()
        .filter_map(|event| match event {
            Ok(crate::ProviderEvent::RateLimitWindow(window)) => Some(window.kind),
            _ => None,
        })
        .collect();
    use crate::RateLimitWindowKind as Kind;
    let kinds = [
        Kind::Requests,
        Kind::Tokens,
        Kind::InputTokens,
        Kind::OutputTokens,
    ];
    assert_eq!(windows, kinds);
    assert!(events.last().is_some_and(Result::is_err));
    let captured = server.join().unwrap().remove(0);
    let lower = captured.to_ascii_lowercase();
    assert!(lower.starts_with("post /v1/messages?beta=true http/1.1"));
    assert!(lower.contains("authorization: bearer adapter-access-test"));
    assert!(lower.contains("user-agent: hull/"));
    assert!(lower.contains("anthropic-beta: oauth-2025-04-20,interleaved-thinking-2025-05-14,context-management-2025-06-27,prompt-caching-scope-2026-01-05,effort-2025-11-24"));
    assert!(!lower.contains("claude-code-20250219"));
    assert!(!lower.contains("x-api-key:"));
    let body = sent_body(&captured);
    assert_eq!(
        body["system"][0]["text"],
        "x-anthropic-billing-header: cc_version=2.1.280; cc_entrypoint=sdk-cli; cch=33f85;"
    );
    assert_eq!(body["system"][1]["text"], "Hull system instructions");
}

#[test]
fn stored_tokens_and_their_store_are_redacted_in_debug() {
    let tokens = stored("hidden-access-value", "hidden-refresh-value", 0);
    let store = file_store();
    store
        .save(&CredentialRef::from("redacted"), &tokens)
        .unwrap();
    assert!(!format!("{tokens:?}").contains("hidden-access-value"));
    assert!(!format!("{store:?}").contains("hidden-access-value"));
}
