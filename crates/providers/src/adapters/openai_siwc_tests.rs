use super::*;
use crate::CredentialRef;
use crate::adapters::oauth_callback::{Callback, parse_callback};
use jsonwebtoken::{EncodingKey, Header, encode, jwk::Jwk};
use keyring_core::{api::CredentialStore, mock};
use serde_json::json;
use std::sync::Arc;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};

fn memory_store() -> KeychainOpenAiSiwcStore {
    let backend: Arc<CredentialStore> =
        mock::Store::new().expect("create in-memory Keychain store");
    KeychainOpenAiSiwcStore::with_store(backend)
}

#[test]
fn disabled_policy_blocks_entry_creation_on_an_existing_store() {
    let backend: Arc<CredentialStore> =
        mock::Store::new().expect("create in-memory Keychain store");

    assert!(matches!(
        super::entry_with_policy(&backend, "profile:route", false),
        Err(OpenAiSiwcError::Other)
    ));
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
        .test_lock_root = Some(Arc::new(temp_dir));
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
            test_lock_root: None,
        }),
    }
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

async fn callback_request(build_request: impl FnOnce(u16) -> String) -> Result<Callback, ()> {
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

#[path = "openai_siwc_tests/id_token.rs"]
mod id_token;
#[path = "openai_siwc_tests/refresh.rs"]
mod refresh;
#[path = "openai_siwc_tests/sign_in.rs"]
mod sign_in;
#[path = "openai_siwc_tests/sign_out.rs"]
mod sign_out;
