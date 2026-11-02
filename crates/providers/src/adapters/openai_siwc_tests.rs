use super::*;
use crate::{
    Capability, CredentialRef, Provider, ProviderError, ProviderId, ProviderRequest, Route,
    RouteCapabilities, RouteId, adapters::OpenAiAdapter,
};
use hull_core::{AttemptId, ContentBlock, Message, MessageId, Role, RunId};
use jsonwebtoken::{EncodingKey, Header, encode, jwk::Jwk};
use keyring_core::{api::CredentialStore, mock};
use serde_json::json;
use std::sync::Arc;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};
use tokio_util::sync::CancellationToken;

#[test]
fn siwc_error_retains_source_without_exposing_it_in_safe_diagnostics() {
    let marker = "private transport detail";
    let error = OpenAiSiwcError::with_source(std::io::Error::other(marker));

    assert_eq!(error.to_string(), "OpenAI sign-in failed");
    assert!(!format!("{error:?}").contains(marker));
    assert_eq!(
        std::error::Error::source(&error)
            .expect("original source")
            .to_string(),
        marker
    );
    assert_eq!(error, OpenAiSiwcError::Other);
}

fn memory_store() -> KeychainOpenAiSiwcStore {
    let backend: Arc<CredentialStore> =
        mock::Store::new().expect("create in-memory Keychain store");
    KeychainOpenAiSiwcStore::with_store(backend)
}

fn manager(store: KeychainOpenAiSiwcStore, token_endpoint: Url) -> OpenAiSiwcSessionManager {
    manager_with_discovery(
        store,
        token_endpoint,
        Url::parse("https://auth.openai.com/.well-known/openid-configuration")
            .expect("discovery URL"),
    )
}

fn manager_with_discovery(
    store: KeychainOpenAiSiwcStore,
    token_endpoint: Url,
    discovery_endpoint: Url,
) -> OpenAiSiwcSessionManager {
    manager_with_jwks(
        store,
        token_endpoint,
        discovery_endpoint,
        Url::parse("https://auth.openai.com/.well-known/jwks.json").expect("JWKS URL"),
    )
}

fn manager_with_jwks(
    store: KeychainOpenAiSiwcStore,
    token_endpoint: Url,
    discovery_endpoint: Url,
    jwks_endpoint: Url,
) -> OpenAiSiwcSessionManager {
    let temp_dir = tempfile::Builder::new()
        .prefix("hull-openai-siwc-test-locks-")
        .tempdir()
        .expect("isolated OpenAI SIWC lock root");
    let mut manager = manager_with_jwks_at_lock_root(
        store,
        token_endpoint,
        discovery_endpoint,
        jwks_endpoint,
        temp_dir.path().to_path_buf(),
    );
    Arc::get_mut(&mut manager.inner)
        .expect("manager is uniquely owned during test construction")
        ._test_lock_root = Some(Arc::new(temp_dir));
    manager
}

fn manager_with_jwks_at_lock_root(
    store: KeychainOpenAiSiwcStore,
    token_endpoint: Url,
    discovery_endpoint: Url,
    jwks_endpoint: Url,
    lock_root: std::path::PathBuf,
) -> OpenAiSiwcSessionManager {
    let client = Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .expect("fixture client");
    OpenAiSiwcSessionManager {
        inner: Arc::new(ManagerInner {
            client,
            store,
            endpoints: Endpoints {
                authorization: Url::parse("https://auth.openai.com/api/accounts/authorize")
                    .expect("authorization URL"),
                token: token_endpoint,
                jwks: jwks_endpoint,
                discovery: discovery_endpoint,
            },
            host_id_lock: AsyncMutex::new(()),
            lock_root,
            _test_lock_root: None,
        }),
    }
}

#[tokio::test]
async fn manager_removes_scoped_lock_root_when_dropped() {
    let sessions = manager(
        memory_store(),
        Url::parse("https://auth.openai.com/api/accounts/oauth/token").expect("token URL"),
    );
    let lock_root = sessions.inner.lock_root.clone();
    let lock = OAuthFileLock::acquire(&lock_root, "openai", "cleanup-proof")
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

#[tokio::test]
async fn siwc_exact_input_count_is_unsupported() {
    let sessions = manager(
        memory_store(),
        Url::parse("https://auth.openai.com/api/accounts/oauth/token").expect("token URL"),
    );
    let adapter = OpenAiAdapter::with_siwc(ProviderId::from("openai"), Arc::new(sessions));
    let route = Route::new(
        RouteId::from("siwc-count-route"),
        ProviderId::from("openai"),
        "https://api.openai.com/v1",
        "gpt-6-luna",
        Some(CredentialRef::from("siwc-profile")),
        RouteCapabilities {
            required: [Capability::Streaming].into_iter().collect(),
            available: [Capability::Streaming, Capability::ToolCalls]
                .into_iter()
                .collect(),
        },
    );
    let request = ProviderRequest::new(
        RunId::new(),
        AttemptId::new(),
        route,
        vec![Message::new(
            MessageId::new(),
            Role::User,
            vec![ContentBlock::Text {
                text: "count this input".to_owned(),
            }],
        )],
        Vec::new(),
        Some(128),
    );

    let result = adapter
        .count_input_tokens(request, CancellationToken::new())
        .await;

    assert!(matches!(result, Err(ProviderError::UnsupportedCapability)));
}

fn test_signing_key() -> EncodingKey {
    let pem = include_str!("fixtures/openai_siwc_test_key.pem");
    let der = base64::engine::general_purpose::STANDARD
        .decode(
            pem.lines()
                .filter(|line| !line.starts_with("-----"))
                .collect::<String>(),
        )
        .expect("decode synthetic SIWC signing key");
    EncodingKey::from_rsa_der(&der)
}

fn signed_id_token(
    nonce: &str,
    audience: &str,
    issuer: &str,
    expires_at: u64,
    subject: &str,
    algorithm: jsonwebtoken::Algorithm,
    kid: &str,
) -> String {
    let mut header = Header::new(algorithm);
    header.kid = Some(kid.to_owned());
    let claims = json!({
        "iss": issuer,
        "sub": subject,
        "aud": audience,
        "exp": expires_at,
        "nonce": nonce,
        "email": "siwc-test@example.invalid"
    });
    let key = if algorithm == jsonwebtoken::Algorithm::RS256 {
        test_signing_key()
    } else {
        EncodingKey::from_secret(b"not-used-by-rs256-validation")
    };
    encode(&header, &claims, &key).expect("sign synthetic ID token")
}

fn test_jwks_json() -> String {
    let mut jwk = Jwk::from_encoding_key(&test_signing_key(), jsonwebtoken::Algorithm::RS256)
        .expect("derive synthetic public JWK");
    jwk.common.key_id = Some("test-kid".to_owned());
    serde_json::to_string(&jsonwebtoken::jwk::JwkSet { keys: vec![jwk] })
        .expect("serialize synthetic JWKS")
}

async fn serve_jwks(listener: TcpListener, requests: usize) {
    let jwks = test_jwks_json();
    for _ in 0..requests {
        let (mut stream, _) = listener.accept().await.expect("accept JWKS request");
        let _request = read_http_request(&mut stream).await;
        let response = format!(
            "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{jwks}",
            jwks.len()
        );
        stream
            .write_all(response.as_bytes())
            .await
            .expect("write JWKS response");
    }
}

async fn send_callback(address: std::net::SocketAddr, state: &str, client_id: Option<&str>) {
    let mut query = format!("state={state}&code=authorization-code");
    if let Some(client_id) = client_id {
        query.push_str("&client_id=");
        query.push_str(client_id);
    }
    let request = format!(
        "GET {CALLBACK_PATH}?{query} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        address.port()
    );
    let mut stream = TcpStream::connect(address).await.expect("connect callback");
    stream
        .write_all(request.as_bytes())
        .await
        .expect("write callback");
    let mut response = Vec::new();
    stream
        .read_to_end(&mut response)
        .await
        .expect("read callback response");
}

async fn send_wrong_host_callback(address: std::net::SocketAddr) {
    let request = format!(
        "GET {CALLBACK_PATH}?state=state&code=authorization-code HTTP/1.1\r\nHost: attacker.invalid:{}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        address.port()
    );
    let mut stream = TcpStream::connect(address)
        .await
        .expect("connect callback listener");
    stream
        .write_all(request.as_bytes())
        .await
        .expect("send wrong-host callback");
    let mut response = Vec::new();
    stream
        .read_to_end(&mut response)
        .await
        .expect("read rejected callback");
}

fn stored_profile(scopes: &[&str], expires_at: u64) -> StoredProfile {
    stored_profile_for("oaiapp_hull-test", scopes, expires_at)
}

fn stored_profile_for(client_id: &str, scopes: &[&str], expires_at: u64) -> StoredProfile {
    StoredProfile {
        client_id: client_id.to_owned(),
        subject: "subject-test".to_owned(),
        email: Some("hull-test@example.invalid".to_owned()),
        access_token: "old-access-test".to_owned(),
        refresh_token: "old-refresh-test".to_owned(),
        id_token: "old-id-test".to_owned(),
        expires_at,
        scopes: scopes.iter().map(|scope| (*scope).to_owned()).collect(),
        host_id: "hull-host-test".to_owned(),
    }
}

fn required_scopes() -> [&'static str; 2] {
    ["resource.invoke", "chatgpt.tokens.use.direct"]
}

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

async fn read_http_request(stream: &mut TcpStream) -> Vec<u8> {
    let mut request = Vec::new();
    let mut chunk = [0_u8; 1024];
    loop {
        let count = stream.read(&mut chunk).await.expect("read fixture request");
        assert_ne!(count, 0, "request ended before the body was complete");
        request.extend_from_slice(&chunk[..count]);
        let Some(header_end) = request.windows(4).position(|window| window == b"\r\n\r\n") else {
            continue;
        };
        let header = String::from_utf8_lossy(&request[..header_end]);
        let body_length = header
            .lines()
            .find_map(|line| {
                let (name, value) = line.split_once(':')?;
                name.eq_ignore_ascii_case("content-length")
                    .then(|| value.trim().parse::<usize>().ok())
                    .flatten()
            })
            .unwrap_or(0);
        if request.len() >= header_end + 4 + body_length {
            return request;
        }
    }
}

async fn callback_request(
    build_request: impl FnOnce(u16) -> String,
) -> Result<Callback, OpenAiSiwcError> {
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
    client
        .write_all(build_request(address.port()).as_bytes())
        .await
        .expect("write callback");
    server.await.expect("callback task")
}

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
    sessions.cancel_sign_in(first);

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
    sessions.cancel_sign_in(second);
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
async fn managers_sharing_the_keychain_serialize_refresh_for_one_registration() {
    let listener = TcpListener::bind(("127.0.0.1", 0))
        .await
        .expect("bind token fixture");
    let endpoint = Url::parse(&format!(
        "http://{}/token",
        listener.local_addr().expect("token address")
    ))
    .expect("token URL");
    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.expect("accept single refresh");
        let _request = read_http_request(&mut stream).await;
        let response =
            r#"{"access_token":"shared-new-access","token_type":"Bearer","expires_in":3600}"#;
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
    let store = KeychainOpenAiSiwcStore::with_store(Arc::clone(&backend));
    let reference = CredentialRef::from("oaiapp_hull-shared");
    store
        .save_profile(&reference, &stored_profile(&required_scopes(), 1))
        .expect("save expired profile");
    let lock_root = tempfile::tempdir().expect("shared temporary lock root");
    let discovery_endpoint = Url::parse("https://auth.openai.com/.well-known/openid-configuration")
        .expect("discovery endpoint");
    let jwks_endpoint =
        Url::parse("https://auth.openai.com/.well-known/jwks.json").expect("JWKS endpoint");
    let first_manager = manager_with_jwks_at_lock_root(
        store.clone(),
        endpoint.clone(),
        discovery_endpoint.clone(),
        jwks_endpoint.clone(),
        lock_root.path().to_path_buf(),
    );
    let second_manager = manager_with_jwks_at_lock_root(
        store.clone(),
        endpoint,
        discovery_endpoint,
        jwks_endpoint,
        lock_root.path().to_path_buf(),
    );

    let (first, second) = tokio::join!(
        first_manager.valid_access_token(&reference),
        second_manager.valid_access_token(&reference)
    );
    assert_eq!(
        first.expect("first manager token").expose(),
        "shared-new-access"
    );
    assert_eq!(
        second.expect("second manager token").expose(),
        "shared-new-access"
    );
    server.await.expect("single refresh fixture task");
}

#[tokio::test]
async fn refresh_waiter_uses_keychain_profile_rotated_by_another_process() {
    use super::super::oauth_file_lock::OAuthFileLock;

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

#[tokio::test]
#[allow(
    clippy::too_many_lines,
    reason = "One integration scenario checks valid and invalid signed-token claims against the JWKS fixture."
)]
async fn id_token_validation_checks_claims_key_id_algorithm_and_signature() {
    let listener = TcpListener::bind(("127.0.0.1", 0))
        .await
        .expect("bind JWKS fixture");
    let jwks_endpoint = Url::parse(&format!(
        "http://{}/jwks",
        listener.local_addr().expect("JWKS address")
    ))
    .expect("JWKS endpoint");
    let server = tokio::spawn(serve_jwks(listener, 9));
    let sessions = manager_with_jwks(
        memory_store(),
        Url::parse("http://127.0.0.1:1/token").expect("token endpoint"),
        Url::parse("https://auth.openai.com/.well-known/openid-configuration")
            .expect("discovery endpoint"),
        jwks_endpoint,
    );
    let expires_at = unix_now() + 600;
    let token = |nonce, audience, issuer, expires_at, subject, algorithm, kid| {
        signed_id_token(nonce, audience, issuer, expires_at, subject, algorithm, kid)
    };
    let valid = token(
        "nonce-test",
        "oaiapp_hull-test",
        ISSUER,
        expires_at,
        "subject-test",
        jsonwebtoken::Algorithm::RS256,
        "test-kid",
    );
    let mut invalid_signature = valid.clone();
    let signature_start = invalid_signature.rfind('.').expect("signature separator") + 1;
    let replacement = if invalid_signature.as_bytes()[signature_start] == b'A' {
        "B"
    } else {
        "A"
    };
    invalid_signature.replace_range(signature_start..=signature_start, replacement);
    let cases = [
        (
            "nonce",
            token(
                "wrong-nonce",
                "oaiapp_hull-test",
                ISSUER,
                expires_at,
                "subject-test",
                jsonwebtoken::Algorithm::RS256,
                "test-kid",
            ),
            "nonce-test",
        ),
        (
            "audience",
            token(
                "nonce-test",
                "oaiapp_other",
                ISSUER,
                expires_at,
                "subject-test",
                jsonwebtoken::Algorithm::RS256,
                "test-kid",
            ),
            "nonce-test",
        ),
        (
            "issuer",
            token(
                "nonce-test",
                "oaiapp_hull-test",
                "https://issuer.invalid",
                expires_at,
                "subject-test",
                jsonwebtoken::Algorithm::RS256,
                "test-kid",
            ),
            "nonce-test",
        ),
        (
            "expiry",
            token(
                "nonce-test",
                "oaiapp_hull-test",
                ISSUER,
                unix_now().saturating_sub(1),
                "subject-test",
                jsonwebtoken::Algorithm::RS256,
                "test-kid",
            ),
            "nonce-test",
        ),
        (
            "kid",
            token(
                "nonce-test",
                "oaiapp_hull-test",
                ISSUER,
                expires_at,
                "subject-test",
                jsonwebtoken::Algorithm::RS256,
                "unknown-kid",
            ),
            "nonce-test",
        ),
        (
            "algorithm",
            token(
                "nonce-test",
                "oaiapp_hull-test",
                ISSUER,
                expires_at,
                "subject-test",
                jsonwebtoken::Algorithm::HS256,
                "test-kid",
            ),
            "nonce-test",
        ),
        ("signature", invalid_signature, "nonce-test"),
        (
            "subject",
            token(
                "nonce-test",
                "oaiapp_hull-test",
                ISSUER,
                expires_at,
                " ",
                jsonwebtoken::Algorithm::RS256,
                "test-kid",
            ),
            "nonce-test",
        ),
    ];

    let identity = sessions
        .validate_id_token(&valid, "oaiapp_hull-test", "nonce-test")
        .await
        .expect("valid signed ID token");
    assert_eq!(identity.subject, "subject-test");
    for (claim, token, nonce) in cases {
        assert!(
            sessions
                .validate_id_token(&token, "oaiapp_hull-test", nonce)
                .await
                .is_err(),
            "invalid {claim} must be rejected"
        );
    }
    server.await.expect("JWKS fixture task");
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

#[tokio::test]
async fn begin_sign_in_does_not_classify_generic_keyring_failure_as_denial() {
    let store = memory_store();
    let entry = store.entry(HOST_ID_ACCOUNT).expect("build host-id entry");
    entry
        .as_any()
        .downcast_ref::<mock::Cred>()
        .expect("mock credential")
        .set_error(keyring_core::error::Error::PlatformFailure(Box::new(
            std::io::Error::other("private platform detail"),
        )));
    let sessions = manager(store, Url::parse(TOKEN_ENDPOINT).expect("token endpoint"));

    let Err(error) = sessions.begin_sign_in(None).await else {
        panic!("generic Keychain failure must block sign-in");
    };
    assert!(!error.is_keychain_denied());
    assert_eq!(error.to_string(), "OpenAI sign-in failed");
    assert!(!format!("{error:?}").contains("private platform detail"));
}
