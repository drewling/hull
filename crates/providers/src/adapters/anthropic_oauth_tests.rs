use super::*;
use keyring_core::{api::CredentialStore, mock};
use std::sync::Mutex;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};

#[derive(Default)]
struct MemoryStore(Mutex<HashMap<String, StoredTokens>>);

impl OAuthStore for MemoryStore {
    fn load(&self, reference: &CredentialRef) -> Result<Option<StoredTokens>, AnthropicOAuthError> {
        Ok(self.0.lock().unwrap().get(reference.as_str()).cloned())
    }

    fn save(
        &self,
        reference: &CredentialRef,
        tokens: &StoredTokens,
    ) -> Result<(), AnthropicOAuthError> {
        self.0
            .lock()
            .unwrap()
            .insert(reference.as_str().to_owned(), tokens.clone());
        Ok(())
    }

    fn remove(&self, reference: &CredentialRef) -> Result<(), AnthropicOAuthError> {
        self.0.lock().unwrap().remove(reference.as_str());
        Ok(())
    }
}

fn manager(store: Arc<MemoryStore>, token: Url) -> AnthropicOAuthSessionManager {
    let client = Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .expect("fixture HTTP client");
    AnthropicOAuthSessionManager::with_parts(
        client,
        store,
        Endpoints {
            authorization: Url::parse(AUTHORIZATION_URL).unwrap(),
            token,
        },
    )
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
    let redirect = query.get("redirect_uri").expect("redirect URI");
    assert!(redirect.starts_with("http://localhost:"));
    assert!(redirect.ends_with(CALLBACK_PATH));
    assert_eq!(query.get("response_type").map(String::as_str), Some("code"));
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
    let manager_task = tokio::spawn({
        let sessions = sessions.clone();
        async move { sessions.complete_sign_in(attempt).await }
    });
    let token_task = tokio::spawn(async move {
        let (mut stream, _) = token_listener.accept().await.unwrap();
        let request = read_request(&mut stream).await;
        let request = String::from_utf8_lossy(&request).to_ascii_lowercase();
        assert!(request.contains("content-type: application/x-www-form-urlencoded"));
        assert!(request.contains("grant_type=authorization_code"));
        assert!(request.contains("state="));
        assert!(!request.contains("anthropic-beta:"));
        let body = r#"{"access_token":"access-live-test","refresh_token":"refresh-live-test","expires_in":3600,"token_type":"Bearer","scope":"user:profile user:inference user:developer"}"#;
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
            .write_all(b"HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncontent-length: 0\r\nconnection: close\r\n\r\n")
            .unwrap();
        String::from_utf8(request).unwrap().to_ascii_lowercase()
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
        [crate::DisclosureCategory::Project].into_iter().collect(),
    );
    let request = crate::ProviderRequest::new(
        hull_core::RunId::new(),
        hull_core::AttemptId::new(),
        route,
        vec![hull_core::Message::new(
            hull_core::MessageId::new(),
            hull_core::Role::User,
            vec![hull_core::ContentBlock::Text {
                text: "hello".to_owned(),
            }],
        )],
        Vec::new(),
        Some(64),
    );
    let _stream = crate::Provider::stream(
        &adapter,
        request,
        tokio_util::sync::CancellationToken::new(),
    )
    .await
    .expect("provider accepts OAuth session");
    let captured = server.join().unwrap();
    assert!(captured.contains("authorization: bearer adapter-access-test"));
    assert!(captured.contains("anthropic-beta: oauth-2025-04-20"));
    assert!(!captured.contains("x-api-key:"));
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
fn keychain_store_uses_hull_service_and_secret_debug_is_redacted() {
    let backend: Arc<CredentialStore> = mock::Store::new().unwrap();
    let store = KeychainAnthropicOAuthStore::with_store(backend);
    let reference = CredentialRef::from("account-keychain-boundary-test");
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
    store.remove(&reference).unwrap();
    store.remove(&reference).unwrap();
}
