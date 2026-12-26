mod session;

use super::*;
use crate::CredentialRef;
use crate::adapters::tests::http::{ok, redirect, reply, serve};
use base64::Engine as _;
use jsonwebtoken::{EncodingKey, Header, encode, jwk::Jwk};
use serde_json::json;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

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

impl FileOpenAiSiwcStore {
    fn save_profile(
        &self,
        reference: &CredentialRef,
        profile: &StoredProfile,
    ) -> Result<(), OAuthError> {
        self.file.save(&profile_account(reference), profile)
    }
}

fn memory_store() -> FileOpenAiSiwcStore {
    FileOpenAiSiwcStore::new(&tempfile::tempdir().expect("scratch data dir").keep())
}

fn manager(store: FileOpenAiSiwcStore, token_endpoint: Url) -> OpenAiSiwcSessionManager {
    manager_with_discovery(
        store,
        token_endpoint,
        Url::parse("https://auth.openai.com/.well-known/openid-configuration")
            .expect("discovery URL"),
    )
}

#[test]
fn codex_responses_request_uses_first_party_account_scoped_headers() {
    let sessions = manager(memory_store(), unused_endpoint());
    let adapter = crate::adapters::OpenAiAdapter::with_siwc_and_timeouts(
        crate::ProviderId::from("openai"),
        Arc::new(sessions),
        std::time::Duration::from_secs(1),
        None,
    );
    let request = |account: Option<&str>, body: serde_json::Value| {
        let secret = Secret::new("fixture-access");
        let account = account.map(str::to_owned);
        adapter.responses_request(&reqwest::Client::new(), &secret, account, &body)
    };
    let built = |body| {
        request(Some("fixture-account"), body)
            .unwrap()
            .build()
            .unwrap()
    };
    let header = |request: &reqwest::Request, name: &str| {
        let value = request.headers().get(name)?;
        value.to_str().ok().map(str::to_owned)
    };
    let body = json!({"model": "gpt-test", "input": "hello", "stream": true});
    let plain = built(body.clone());
    assert_eq!(plain.method(), "POST");
    assert_eq!(
        plain.url().as_str(),
        "https://chatgpt.com/backend-api/codex/responses"
    );
    for (name, value) in [
        ("authorization", Some("Bearer fixture-access")),
        ("chatgpt-account-id", Some("fixture-account")),
        ("originator", Some("codex_cli_rs")),
        ("openai-beta", Some("responses=experimental")),
        ("accept", Some("text/event-stream")),
        ("session_id", None),
    ] {
        assert_eq!(header(&plain, name).as_deref(), value, "{name}");
    }
    // The cache key is sent as the session.
    let keyed = built(json!({"prompt_cache_key": "seat-1"}));
    assert_eq!(header(&keyed, "session_id").as_deref(), Some("seat-1"));
    assert!(matches!(
        request(None, body),
        Err(crate::ProviderError::CodexAccountUnavailable)
    ));
}

fn unused_endpoint() -> Url {
    Url::parse("http://127.0.0.1:9/token").expect("unused endpoint")
}

/// A sign-in service endpoint that answers one request with `response`.
fn endpoint(response: String) -> (Url, std::thread::JoinHandle<Vec<String>>) {
    let (url, server) = serve(vec![response]);
    (Url::parse(&url).expect("fixture URL"), server)
}

fn unavailable() -> String {
    reply("500 Unavailable", "", "")
}

fn form(request: &str) -> HashMap<String, String> {
    let body = request.split_once("\r\n\r\n").expect("form body").1;
    url::form_urlencoded::parse(body.as_bytes())
        .into_owned()
        .collect()
}

fn query(attempt: &OpenAiSiwcSignInAttempt) -> HashMap<String, String> {
    let url = attempt.authorization_url();
    url.query_pairs().into_owned().collect()
}

async fn bound() -> (tokio::net::TcpListener, Url) {
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .expect("bind fixture");
    let url = format!("http://{}/token", listener.local_addr().expect("address"));
    (listener, Url::parse(&url).expect("fixture URL"))
}

/// Takes one request, waits for `released`, then answers it and returns what was sent.
fn answer(
    listener: tokio::net::TcpListener,
    released: impl Future<Output = ()> + Send + 'static,
    response: String,
) -> tokio::task::JoinHandle<String> {
    tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.expect("accept request");
        let mut request = vec![0; 16 * 1024];
        let count = stream.read(&mut request).await.expect("read request");
        released.await;
        stream
            .write_all(response.as_bytes())
            .await
            .expect("write response");
        String::from_utf8_lossy(&request[..count]).into_owned()
    })
}

fn manager_with_discovery(
    store: FileOpenAiSiwcStore,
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
    store: FileOpenAiSiwcStore,
    token_endpoint: Url,
    discovery_endpoint: Url,
    jwks_endpoint: Url,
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
                authorization: Url::parse(AUTHORIZATION_ENDPOINT).expect("authorization URL"),
                token: token_endpoint,
                jwks: jwks_endpoint,
                discovery: discovery_endpoint,
            },
        }),
    }
}

async fn sign_in_port_lock() -> std::fs::File {
    tokio::task::spawn_blocking(|| {
        let file = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open("/tmp/hull-codex-callback-port.lock")
            .expect("open Codex callback port lock");
        file.lock().expect("lock fixed Codex callback port");
        file
    })
    .await
    .expect("lock task")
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

fn id_claims(nonce: &str, audience: &str, subject: &str) -> serde_json::Value {
    json!({
        "iss": ISSUER,
        "sub": subject,
        "aud": audience,
        "exp": unix_now() + 3600,
        "nonce": nonce,
        "email": "siwc-test@example.invalid",
        "https://api.openai.com/auth": {"chatgpt_account_id": "fixture-account"}
    })
}

fn signed_id_token(
    claims: &serde_json::Value,
    algorithm: jsonwebtoken::Algorithm,
    kid: &str,
) -> String {
    let mut header = Header::new(algorithm);
    header.kid = Some(kid.to_owned());
    let key = if algorithm == jsonwebtoken::Algorithm::RS256 {
        test_signing_key()
    } else {
        EncodingKey::from_secret(b"not-used-by-rs256-validation").unwrap()
    };
    encode(&header, claims, &key).expect("sign synthetic ID token")
}

fn test_jwks_json() -> String {
    let mut jwk = Jwk::from_encoding_key(&test_signing_key(), jsonwebtoken::Algorithm::RS256)
        .expect("derive synthetic public JWK");
    jwk.common.key_id = Some("test-kid".to_owned());
    serde_json::to_string(&jsonwebtoken::jwk::JwkSet { keys: vec![jwk] })
        .expect("serialize synthetic JWKS")
}

/// The token a successful code exchange returns for `subject`.
fn code_grant(nonce: &str, subject: &str, access: &str, refresh: &str) -> String {
    let claims = id_claims(nonce, CLIENT_ID, subject);
    json!({
        "access_token": access,
        "refresh_token": refresh,
        "id_token": signed_id_token(&claims, jsonwebtoken::Algorithm::RS256, "test-kid"),
        "token_type": "Bearer",
        "expires_in": 3600
    })
    .to_string()
}

fn stored_profile(expires_at: u64) -> StoredProfile {
    stored_profile_for(CLIENT_ID, expires_at)
}

fn stored_profile_for(client_id: &str, expires_at: u64) -> StoredProfile {
    StoredProfile {
        client_id: client_id.to_owned(),
        subject: "subject-test".to_owned(),
        access_token: "old-access-test".to_owned(),
        refresh_token: "old-refresh-test".to_owned(),
        id_token: "old-id-test".to_owned(),
        expires_at,
    }
}

fn account_id_token(account: &str) -> String {
    let claims = json!({"https://api.openai.com/auth": {"chatgpt_account_id": account}});
    format!(
        "fixture.{}.signature",
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(claims.to_string())
    )
}

#[test]
fn saved_profile_uses_id_token_account_before_access_token() {
    let mut profile = stored_profile(unix_now() + 3600);
    profile.id_token = account_id_token("id-account");
    profile.access_token = account_id_token("access-account");
    let (_, account) = profile.clone().into_access_token();
    assert_eq!(account.as_deref(), Some("id-account"));
    profile.id_token.clear();
    let (_, account) = profile.clone().into_access_token();
    assert_eq!(account.as_deref(), Some("access-account"));
}

#[tokio::test]
async fn sign_in_request_uses_fixed_codex_client_scopes_redirect_and_pkce() {
    let _port_lock = sign_in_port_lock().await;
    let sessions = manager(
        memory_store(),
        Url::parse(TOKEN_ENDPOINT).expect("token URL"),
    );

    let attempt = sessions.begin_sign_in(None).await.expect("begin sign-in");
    assert_eq!(
        attempt
            .listener
            .local_addr()
            .expect("callback address")
            .port(),
        1455
    );
    assert_eq!(
        attempt.authorization_url().host_str(),
        Some("auth.openai.com")
    );
    assert_eq!(attempt.authorization_url().path(), "/oauth/authorize");
    let mut query = query(&attempt);
    let scopes = query.remove("scope").expect("requested scopes");
    assert_eq!(
        scopes.split_ascii_whitespace().collect::<HashSet<_>>(),
        HashSet::from([
            "openid",
            "profile",
            "email",
            "offline_access",
            "api.connectors.read",
            "api.connectors.invoke",
        ])
    );
    query.remove("state").expect("state");
    query.remove("nonce").expect("nonce");
    let challenge = pkce_challenge(&attempt.verifier);
    // Every other parameter, so an ID token hint or agent parameter would fail.
    let expected = [
        ("client_id", CLIENT_ID),
        ("response_type", "code"),
        ("redirect_uri", REDIRECT_URI),
        ("code_challenge_method", "S256"),
        ("code_challenge", challenge.as_str()),
        ("id_token_add_organizations", "true"),
        ("codex_cli_simplified_flow", "true"),
        ("originator", "codex_cli_rs"),
    ];
    let expected = expected.map(|(key, value)| (key.to_owned(), value.to_owned()));
    assert_eq!(query, HashMap::from(expected));
}

#[tokio::test]
async fn complete_sign_in_validates_callback_and_signed_identity_before_persisting() {
    let _port_lock = sign_in_port_lock().await;
    let (token_listener, token_endpoint) = bound().await;
    let (jwks_endpoint, jwks_server) = endpoint(ok(&test_jwks_json()));
    let store = memory_store();
    let sessions = manager_with_jwks(
        store.clone(),
        token_endpoint,
        unused_endpoint(),
        jwks_endpoint,
    );
    let attempt = sessions.begin_sign_in(None).await.expect("begin sign-in");
    let expected_verifier = attempt.verifier.clone();
    let response = code_grant(
        &attempt.nonce,
        "hull-account-subject",
        "verified-access-test",
        "verified-refresh-test",
    );
    let token_server = answer(token_listener, async {}, ok(&response));
    let callback = format!(
        "state={}&code=authorization-code&client_id={CLIENT_ID}",
        attempt.state
    );
    let complete = {
        let sessions = sessions.clone();
        tokio::spawn(async move { sessions.complete_sign_in(attempt, None).await })
    };
    // A request for another host is ignored.
    redirect(
        1455,
        "attacker.invalid",
        "state=state&code=authorization-code",
    )
    .await;
    redirect(1455, "localhost", &callback).await;

    let reference = complete
        .await
        .expect("complete sign-in task")
        .expect("complete validated sign-in");
    assert_eq!(reference.as_str(), CLIENT_ID);
    let profile = store
        .load_profile(&reference)
        .expect("read persisted profile")
        .expect("profile persisted after validation");
    assert_eq!(profile.client_id, CLIENT_ID);
    assert_eq!(profile.subject, "hull-account-subject");
    assert_eq!(profile.access_token, "verified-access-test");
    assert_eq!(profile.refresh_token, "verified-refresh-test");
    let (_, account) = profile.clone().into_access_token();
    assert_eq!(account.as_deref(), Some("fixture-account"));
    let fields = form(&token_server.await.expect("token fixture task"));
    for (name, value) in [
        ("client_id", CLIENT_ID),
        ("grant_type", "authorization_code"),
        ("code", "authorization-code"),
        ("code_verifier", expected_verifier.as_str()),
        ("redirect_uri", REDIRECT_URI),
    ] {
        assert_eq!(fields.get(name).map(String::as_str), Some(value), "{name}");
    }
    jwks_server.join().expect("JWKS fixture");
}

#[tokio::test]
async fn complete_sign_in_rejects_wrong_state_and_client_id_before_token_exchange() {
    let _port_lock = sign_in_port_lock().await;
    let store = memory_store();
    let reference = CredentialRef::from(CLIENT_ID);
    store
        .save_profile(
            &reference,
            &stored_profile_for(CLIENT_ID, unix_now() + 3600),
        )
        .expect("save existing registration");
    let sessions = manager(store.clone(), unused_endpoint());

    for wrong_state in [true, false] {
        let attempt = sessions
            .begin_sign_in(Some(reference.clone()))
            .await
            .expect("begin reauthorization");
        let (state, client_id) = if wrong_state {
            ("wrong-state", CLIENT_ID)
        } else {
            (attempt.state.as_str(), "other-client")
        };
        let callback = format!("state={state}&code=authorization-code&client_id={client_id}");
        let complete = {
            let sessions = sessions.clone();
            tokio::spawn(async move { sessions.complete_sign_in(attempt, None).await })
        };
        redirect(1455, "localhost", &callback).await;
        assert!(complete.await.expect("complete-sign-in task").is_err());
    }

    let unchanged = store
        .load_profile(&reference)
        .expect("load unchanged registration")
        .expect("registration remains stored");
    assert_eq!(unchanged.access_token, "old-access-test");
    assert_eq!(unchanged.client_id, CLIENT_ID);
}

#[tokio::test]
async fn id_token_validation_checks_claims_key_id_algorithm_and_signature() {
    use jsonwebtoken::Algorithm::{HS256, RS256};
    // The valid token and each invalid one fetch the keys once, except where the header fails.
    let jwks = ok(&test_jwks_json());
    let (jwks_url, _server) = crate::adapters::tests::http::serve_with(9, move |_, _| jwks.clone());
    let sessions = manager_with_jwks(
        memory_store(),
        unused_endpoint(),
        unused_endpoint(),
        Url::parse(&jwks_url).expect("JWKS endpoint"),
    );
    let claims = id_claims("nonce-test", "oaiapp_hull-test", "subject-test");
    let valid = signed_id_token(&claims, RS256, "test-kid");
    let identity = sessions
        .validate_id_token(&valid, "oaiapp_hull-test", "nonce-test")
        .await
        .expect("valid signed ID token");
    assert_eq!(identity.subject, "subject-test");

    let mut invalid_signature = valid.clone();
    let signature_start = invalid_signature.rfind('.').expect("signature separator") + 1;
    let replacement = if invalid_signature.as_bytes()[signature_start] == b'A' {
        "B"
    } else {
        "A"
    };
    invalid_signature.replace_range(signature_start..=signature_start, replacement);
    let mut cases = vec![
        ("signature", invalid_signature),
        ("kid", signed_id_token(&claims, RS256, "unknown-kid")),
        ("algorithm", signed_id_token(&claims, HS256, "test-kid")),
    ];
    for (claim, value) in [
        ("nonce", json!("wrong-nonce")),
        ("aud", json!("oaiapp_other")),
        ("iss", json!("https://issuer.invalid")),
        ("exp", json!(unix_now().saturating_sub(1))),
        ("sub", json!(" ")),
    ] {
        let mut claims = claims.clone();
        claims[claim] = value;
        cases.push((claim, signed_id_token(&claims, RS256, "test-kid")));
    }
    for (claim, token) in cases {
        let result = sessions
            .validate_id_token(&token, "oaiapp_hull-test", "nonce-test")
            .await;
        assert!(result.is_err(), "invalid {claim} must be rejected");
    }
}

#[tokio::test]
async fn cancelling_reauthentication_preserves_the_existing_session() {
    let _port_lock = sign_in_port_lock().await;
    let store = memory_store();
    let reference = CredentialRef::from(CLIENT_ID);
    store
        .save_profile(&reference, &stored_profile(unix_now() + 3600))
        .expect("save existing session");
    let sessions = manager(store.clone(), unused_endpoint());
    let attempt = sessions
        .begin_sign_in(Some(reference.clone()))
        .await
        .expect("begin sign-in");
    let denied = format!("state={}&error=access_denied", attempt.state);
    let complete = {
        let sessions = sessions.clone();
        tokio::spawn(async move { sessions.complete_sign_in(attempt, None).await })
    };
    redirect(1455, "localhost", &denied).await;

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
async fn begin_sign_in_starts_fresh_when_the_saved_profile_is_gone() {
    let sessions = manager(
        memory_store(),
        Url::parse(TOKEN_ENDPOINT).expect("token endpoint"),
    );

    let attempt = sessions
        .begin_sign_in(Some(CredentialRef::from(CLIENT_ID)))
        .await
        .expect("metadata without a credential must not block sign-in");

    assert!(attempt.saved.is_none());
}

#[tokio::test]
async fn begin_sign_in_logs_an_unreadable_profile_without_its_details() {
    let store = memory_store();
    let reference = CredentialRef::from(CLIENT_ID);
    store
        .file
        .save(&profile_account(&reference), &"synthetic source sentinel")
        .expect("save unreadable profile");
    let sessions = manager(store, Url::parse(TOKEN_ENDPOINT).expect("token endpoint"));
    let trace_bytes = Arc::new(std::sync::Mutex::new(Vec::new()));
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::WARN)
        .with_ansi(false)
        .without_time()
        .with_writer(TraceBuffer(Arc::clone(&trace_bytes)))
        .finish();
    let _subscriber_guard = tracing::subscriber::set_default(subscriber);

    let Err(error) = sessions.begin_sign_in(Some(reference)).await else {
        panic!("an unreadable profile must stop sign-in");
    };

    assert_eq!(error.to_string(), "sign-in failed");
    let diagnostics = String::from_utf8(trace_bytes.lock().expect("trace buffer mutex").clone())
        .expect("diagnostics are valid UTF-8");
    let quote = '"';
    assert!(diagnostics.contains(&format!("stage={quote}begin{quote}")));
    assert!(diagnostics.contains(&format!("substep={quote}profile_read{quote}")));
    assert!(!diagnostics.contains("synthetic source sentinel"));
}
