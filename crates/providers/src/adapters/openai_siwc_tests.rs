use super::*;
use keyring_core::{api::CredentialStore, mock};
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
                jwks: Url::parse("https://auth.openai.com/.well-known/jwks.json")
                    .expect("JWKS URL"),
                discovery: Url::parse("https://auth.openai.com/.well-known/openid-configuration")
                    .expect("discovery URL"),
            },
            host_id_lock: AsyncMutex::new(()),
            refresh_locks: Mutex::new(HashMap::new()),
        }),
    }
}

fn stored_profile(scopes: &[&str], expires_at: u64) -> StoredProfile {
    StoredProfile {
        client_id: "oaiapp_hull-test".to_owned(),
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
