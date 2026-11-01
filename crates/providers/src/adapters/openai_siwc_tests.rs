use super::*;
use crate::CredentialRef;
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
    manager_with_jwks_at_lock_root(
        store,
        token_endpoint,
        discovery_endpoint,
        jwks_endpoint,
        test_lock_root(),
    )
}

fn test_lock_root() -> std::path::PathBuf {
    std::env::temp_dir().join(format!(
        "hull-openai-siwc-test-locks-{}",
        std::process::id()
    ))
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
    let first_manager = manager(store.clone(), endpoint.clone());
    let second_manager = manager(store.clone(), endpoint);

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


