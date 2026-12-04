mod session;

use super::*;
use crate::CredentialRef;
use base64::Engine as _;
use jsonwebtoken::{EncodingKey, Header, encode, jwk::Jwk};
use keyring_core::{api::CredentialStore, mock};
use serde_json::json;
use std::collections::HashMap;
use std::sync::Arc;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};

#[derive(Clone)]
struct TraceBuffer(Arc<std::sync::Mutex<Vec<u8>>>);

impl std::io::Write for TraceBuffer {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0
            .lock()
            .map_err(|_| std::io::Error::other("trace buffer mutex is poisoned"))?
            .extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for TraceBuffer {
    type Writer = Self;

    fn make_writer(&'a self) -> Self::Writer {
        self.clone()
    }
}

fn memory_store() -> KeychainOpenAiSiwcStore {
    let backend: Arc<CredentialStore> =
        mock::Store::new().expect("create in-memory Keychain store");
    KeychainOpenAiSiwcStore::with_store(backend)
}

impl KeychainOpenAiSiwcStore {
    fn with_store(store: Arc<CredentialStore>) -> Self {
        Self {
            keychain: KeychainService::with_store(store, KEYCHAIN_SERVICE),
        }
    }
}

fn manager(store: KeychainOpenAiSiwcStore, token_endpoint: Url) -> TestSessionManager {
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
) -> TestSessionManager {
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
) -> TestSessionManager {
    let lock_root = Arc::new(
        tempfile::Builder::new()
            .prefix("hull-openai-siwc-test-locks-")
            .tempdir()
            .expect("isolated OpenAI SIWC lock root"),
    );
    let sessions = manager_with_jwks_at_lock_root(
        store,
        token_endpoint,
        discovery_endpoint,
        jwks_endpoint,
        lock_root.path().to_path_buf(),
    );
    TestSessionManager {
        sessions,
        _lock_root: lock_root,
    }
}

// Keep the lock directory alive for cloned managers while refresh tasks run.
#[derive(Clone)]
struct TestSessionManager {
    sessions: OpenAiSiwcSessionManager,
    _lock_root: Arc<tempfile::TempDir>,
}

impl std::ops::Deref for TestSessionManager {
    type Target = OpenAiSiwcSessionManager;

    fn deref(&self) -> &Self::Target {
        &self.sessions
    }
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
        }),
    }
}

fn test_signing_key() -> EncodingKey {
    let pem = include_str!("../fixtures/openai_siwc_test_key.pem");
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

async fn send_cancel_callback(address: std::net::SocketAddr, state: &str) {
    let request = format!(
        "GET {CALLBACK_PATH}?state={state}&error=access_denied HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        address.port()
    );
    let mut stream = TcpStream::connect(address).await.expect("connect callback");
    stream
        .write_all(request.as_bytes())
        .await
        .expect("write cancellation callback");
    let mut response = Vec::new();
    stream
        .read_to_end(&mut response)
        .await
        .expect("read cancellation callback response");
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

#[test]
fn saved_profile_uses_id_token_account_before_access_token() {
    let jwt = |account: &str| {
        let claims = json!({"https://api.openai.com/auth": {"chatgpt_account_id": account}});
        format!(
            "fixture.{}.signature",
            base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(claims.to_string())
        )
    };
    let mut profile = stored_profile(&required_scopes(), unix_now() + 3600);
    profile.id_token = jwt("id-account");
    profile.access_token = jwt("access-account");
    let (_, account) = profile.clone().into_access_token();
    assert_eq!(account.as_deref(), Some("id-account"));
    profile.id_token.clear();
    let (_, account) = profile.clone().into_access_token();
    assert_eq!(account.as_deref(), Some("access-account"));
}

#[test]
fn missing_account_diagnostics_show_claim_names_not_values() {
    let trace_bytes = Arc::new(std::sync::Mutex::new(Vec::new()));
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::INFO)
        .with_ansi(false)
        .without_time()
        .with_writer(TraceBuffer(Arc::clone(&trace_bytes)))
        .finish();
    let _guard = tracing::subscriber::set_default(subscriber);
    let claims = json!({"sub": "private-subject", "https://api.openai.com/auth": {"chatgpt_plan_type": "private-plan"}});
    let mut profile = stored_profile(&required_scopes(), unix_now() + 3600);
    profile.id_token = format!(
        "fixture.{}.signature",
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(claims.to_string())
    );
    profile.access_token = "private-opaque-token".to_owned();
    let (_, account) = profile.into_access_token();
    assert!(account.is_none());
    let output = String::from_utf8(trace_bytes.lock().unwrap().clone()).unwrap();
    assert!(output.contains("chatgpt_plan_type"));
    assert!(output.contains("chatgpt_account_id"));
    assert!(!output.contains("private-subject"));
    assert!(!output.contains("private-plan"));
    assert!(!output.contains("private-opaque-token"));
}

fn required_scopes() -> [&'static str; 2] {
    ["resource.invoke", "chatgpt.tokens.use.direct"]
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
        tokio::spawn(async move { sessions.complete_sign_in(attempt, None).await })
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
            tokio::spawn(async move { sessions.complete_sign_in(attempt, None).await })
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
#[expect(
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
async fn cancelling_reauthentication_preserves_the_existing_session() {
    let backend: Arc<CredentialStore> = mock::Store::new().expect("create in-memory store");
    let store = KeychainOpenAiSiwcStore::with_store(Arc::clone(&backend));
    let reference = CredentialRef::from("oaiapp_hull-test");
    store
        .save_profile(
            &reference,
            &stored_profile(&required_scopes(), unix_now() + 3600),
        )
        .expect("save existing session");
    let sessions = manager(
        store.clone(),
        Url::parse("http://127.0.0.1:1/token").expect("unused token endpoint"),
    );
    let attempt = sessions
        .begin_sign_in(Some(reference.clone()))
        .await
        .expect("begin sign-in");
    let callback_address = attempt.listener.local_addr().expect("callback address");
    let expected_state = attempt.state.clone();
    let complete = {
        let sessions = sessions.clone();
        tokio::spawn(async move { sessions.complete_sign_in(attempt, None).await })
    };

    send_cancel_callback(callback_address, &expected_state).await;

    assert!(matches!(
        complete.await.expect("complete-sign-in task"),
        Err(OAuthError::UserCancelled)
    ));
    let saved = store
        .load_profile(&reference)
        .expect("load session")
        .expect("session remains");
    assert_eq!(saved.access_token, "old-access-test");
    assert_eq!(saved.refresh_token, "old-refresh-test");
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
        tokio::spawn(async move { sessions.complete_sign_in(attempt, None).await })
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
async fn begin_sign_in_logs_fixed_substep_for_non_denied_keychain_failure() {
    let backend: Arc<CredentialStore> = mock::Store::new().expect("create in-memory store");
    let store = KeychainOpenAiSiwcStore::with_store(Arc::clone(&backend));
    let entry = backend
        .build(KEYCHAIN_SERVICE, HOST_ID_ACCOUNT, None)
        .expect("build host-id entry");
    entry
        .as_any()
        .downcast_ref::<mock::Cred>()
        .expect("mock credential")
        .set_error(keyring_core::error::Error::PlatformFailure(Box::new(
            std::io::Error::other("synthetic source sentinel"),
        )));
    let sessions = manager(store, Url::parse(TOKEN_ENDPOINT).expect("token endpoint"));
    let trace_bytes = Arc::new(std::sync::Mutex::new(Vec::new()));
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::WARN)
        .with_ansi(false)
        .without_time()
        .with_writer(TraceBuffer(Arc::clone(&trace_bytes)))
        .finish();
    let _subscriber_guard = tracing::subscriber::set_default(subscriber);

    let Err(error) = sessions.begin_sign_in(None).await else {
        panic!("mock Keychain failure must stop sign-in");
    };

    assert!(!error.is_keychain_denied());
    let diagnostics = String::from_utf8(trace_bytes.lock().expect("trace buffer mutex").clone())
        .expect("diagnostics are valid UTF-8");
    let quote = '"';
    assert!(diagnostics.contains(&format!("stage={quote}begin{quote}")));
    assert!(diagnostics.contains(&format!("substep={quote}keychain_read{quote}")));
    assert!(diagnostics.contains(&format!("error_class={quote}other{quote}")));
    assert!(!diagnostics.contains("synthetic source sentinel"));
}

#[tokio::test]
async fn begin_sign_in_classifies_no_default_keychain_without_platform_details() {
    let backend: Arc<CredentialStore> = mock::Store::new().expect("create in-memory store");
    let store = KeychainOpenAiSiwcStore::with_store(Arc::clone(&backend));
    let entry = backend
        .build(KEYCHAIN_SERVICE, HOST_ID_ACCOUNT, None)
        .expect("build host-id entry");
    entry
        .as_any()
        .downcast_ref::<mock::Cred>()
        .expect("mock credential")
        .set_error(keyring_core::error::Error::PlatformFailure(Box::new(
            security_framework::base::Error::from_code(
                super::super::keychain::ERR_SEC_NO_DEFAULT_KEYCHAIN,
            ),
        )));
    let sessions = manager(store, Url::parse(TOKEN_ENDPOINT).expect("token endpoint"));
    let trace_bytes = Arc::new(std::sync::Mutex::new(Vec::new()));
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::WARN)
        .with_ansi(false)
        .without_time()
        .with_writer(TraceBuffer(Arc::clone(&trace_bytes)))
        .finish();
    let _subscriber_guard = tracing::subscriber::set_default(subscriber);

    let Err(error) = sessions.begin_sign_in(None).await else {
        panic!("synthetic no-default-Keychain error must stop sign-in");
    };

    assert!(error.is_no_default_keychain());
    assert!(!error.is_keychain_denied());
    assert_eq!(error.to_string(), "sign-in failed");
    let diagnostics = String::from_utf8(trace_bytes.lock().expect("trace buffer mutex").clone())
        .expect("diagnostics are valid UTF-8");
    let quote = '"';
    assert!(diagnostics.contains(&format!("stage={quote}begin{quote}")));
    assert!(diagnostics.contains(&format!("substep={quote}keychain_read{quote}")));
    assert!(diagnostics.contains(&format!("error_class={quote}no_default_keychain{quote}")));
    assert!(!diagnostics.contains("-25307"));
}

#[tokio::test]
async fn begin_sign_in_preserves_keychain_access_denial_without_exposing_details() {
    let backend: Arc<CredentialStore> = mock::Store::new().expect("create in-memory store");
    let store = KeychainOpenAiSiwcStore::with_store(Arc::clone(&backend));
    let entry = backend
        .build(KEYCHAIN_SERVICE, HOST_ID_ACCOUNT, None)
        .expect("build host-id entry");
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
    assert_eq!(error.to_string(), "sign-in failed");
    assert!(!format!("{error:?}").contains("private platform detail"));
}
