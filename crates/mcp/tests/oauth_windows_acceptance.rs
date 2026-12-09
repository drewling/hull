#![cfg(windows)]

//! End-to-end, synthetic acceptance for the public Windows MCP OAuth flow.
//!
//! This test uses only an ephemeral loopback OAuth server, a synthetic grant/token, a scratch
//! auth directory, and the `open_url` callback. It never launches a browser or uses real accounts.

use std::{
    io::Write,
    net::{IpAddr, TcpStream},
    sync::{Arc, Mutex},
    time::Duration,
};

use hull_mcp::{HttpHeaders, McpSession, SessionKey};
use serde_json::{Value, json};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream as TokioTcpStream},
    task::JoinHandle,
    time::timeout,
};
use tokio_util::sync::CancellationToken;

const ACCESS_TOKEN: &str = "synthetic-oauth-access-token";

#[tokio::test]
async fn public_sign_in_persists_windows_credentials_for_a_reopened_http_session() {
    let temp = tempfile::tempdir().expect("scratch directory");
    let auth_directory = temp.path().join("auth");
    let (endpoint, bearer_seen, server_task) = start_fake_server().await;
    let outcome = timeout(Duration::from_secs(15), async {
        // Exercise the same public API used by the UI. The callback simulates a user-approved
        // authorization response and returns immediately after writing the loopback request.
        hull_mcp::sign_in(&endpoint, &auth_directory, |authorization_url| {
            deliver_synthetic_callback(authorization_url)?;
            Ok(true)
        })
        .await
        .unwrap_or_else(|error| {
            let mut cause: Option<&dyn std::error::Error> = Some(&error);
            let mut chain = Vec::new();
            while let Some(current) = cause {
                chain.push(current.to_string());
                cause = current.source();
            }
            panic!(
                "synthetic public OAuth sign-in failed: {}",
                chain.join(" / ")
            );
        });

        // A new session reconstructs the manager and reloads the protected credential record.
        // The fake server accepts only the synthetic bearer, proving it was persisted and used.
        let cancellation = CancellationToken::new();
        let expected_bearer = format!("Bearer {ACCESS_TOKEN}");
        let session = McpSession::connect_http(
            SessionKey::new(
                hull_core::ProjectId::new(),
                "oauth-acceptance",
                hull_core::ContentHash::sha256(b"synthetic oauth acceptance"),
            ),
            endpoint,
            HttpHeaders::default(),
            Some(&auth_directory),
            cancellation.clone(),
        )
        .await
        .unwrap_or_else(|error| {
            let mut cause: Option<&dyn std::error::Error> = Some(&error);
            let mut chain = Vec::new();
            while let Some(current) = cause {
                chain.push(current.to_string());
                cause = current.source();
            }
            panic!(
                "synthetic reopened MCP session failed: {}",
                chain.join(" / ")
            );
        });

        assert_eq!(
            bearer_seen.lock().expect("bearer capture lock").as_deref(),
            Some(expected_bearer.as_str()),
            "reopened HTTP session must send the token saved by public sign_in"
        );

        cancellation.cancel();
        drop(session);
    })
    .await;
    server_task.abort();
    outcome.expect("synthetic OAuth acceptance must finish within 15 seconds");
}

fn deliver_synthetic_callback(authorization_url: &str) -> std::io::Result<()> {
    let authorization = reqwest::Url::parse(authorization_url)
        .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))?;
    let mut redirect = authorization
        .query_pairs()
        .find_map(|(name, value)| (name == "redirect_uri").then(|| value.into_owned()))
        .ok_or_else(|| std::io::Error::other("authorization URL omitted redirect_uri"))?;
    let state = authorization
        .query_pairs()
        .find_map(|(name, value)| (name == "state").then(|| value.into_owned()))
        .ok_or_else(|| std::io::Error::other("authorization URL omitted state"))?;
    let callback = reqwest::Url::parse_with_params(
        &redirect,
        [
            ("code", "synthetic-authorization-code"),
            ("state", state.as_str()),
        ],
    )
    .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))?;
    redirect = callback.to_string();
    let callback = reqwest::Url::parse(&redirect)
        .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))?;
    let host = callback
        .host_str()
        .and_then(|host| host.parse::<IpAddr>().ok())
        .ok_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::InvalidInput, "non-IP callback host")
        })?;
    if !host.is_loopback() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "callback destination is not loopback",
        ));
    }
    if callback.path() != "/callback" || callback.port().is_none() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "callback URI is not the expected explicit-port loopback route",
        ));
    }
    let address = callback
        .socket_addrs(|| None)
        .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidInput, error))?
        .into_iter()
        .next()
        .ok_or_else(|| std::io::Error::other("callback URI has no socket address"))?;
    let mut stream = TcpStream::connect_timeout(&address, Duration::from_secs(2))?;
    let target = match callback.query() {
        Some(query) => format!("{}?{query}", callback.path()),
        None => callback.path().to_owned(),
    };
    write!(
        stream,
        "GET {target} HTTP/1.1\r\nHost: {}\r\nConnection: close\r\n\r\n",
        callback.host_str().unwrap_or("127.0.0.1")
    )?;
    stream.flush()?;
    Ok(())
}

async fn start_fake_server() -> (String, Arc<Mutex<Option<String>>>, JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind loopback");
    let address = listener.local_addr().expect("loopback address");
    let origin = format!("http://{address}");
    let endpoint = format!("{origin}/mcp");
    let bearer_seen = Arc::new(Mutex::new(None));
    let captured = Arc::clone(&bearer_seen);
    let server_task = tokio::spawn(async move {
        loop {
            let Ok((stream, _)) = listener.accept().await else {
                break;
            };
            let captured = Arc::clone(&captured);
            let origin = origin.clone();
            tokio::spawn(async move {
                let _ = handle_request(stream, &origin, captured).await;
            });
        }
    });
    (endpoint, bearer_seen, server_task)
}

async fn handle_request(
    mut stream: TokioTcpStream,
    origin: &str,
    bearer_seen: Arc<Mutex<Option<String>>>,
) -> std::io::Result<()> {
    let mut request = Vec::with_capacity(4096);
    let mut chunk = [0_u8; 2048];
    let header_end;
    loop {
        let count = stream.read(&mut chunk).await?;
        if count == 0 {
            return Ok(());
        }
        request.extend_from_slice(&chunk[..count]);
        if let Some(index) = request.windows(4).position(|window| window == b"\r\n\r\n") {
            header_end = index + 4;
            break;
        }
        if request.len() > 32 * 1024 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "oversize headers",
            ));
        }
    }
    let header_text = std::str::from_utf8(&request[..header_end])
        .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))?
        .to_owned();
    let first_line = header_text.lines().next().unwrap_or_default();
    let mut request_parts = first_line.split_ascii_whitespace();
    let method = request_parts.next().unwrap_or_default();
    let path = request_parts.next().unwrap_or_default();
    let content_length = header_text
        .lines()
        .find_map(|line| {
            let (name, value) = line.split_once(':')?;
            name.eq_ignore_ascii_case("content-length")
                .then(|| value.trim().parse::<usize>().ok())
                .flatten()
        })
        .unwrap_or(0);
    let body_end = header_end.saturating_add(content_length);
    if body_end > 64 * 1024 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "oversize fixture request",
        ));
    }
    while request.len() < body_end {
        let count = stream.read(&mut chunk).await?;
        if count == 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                "short request body",
            ));
        }
        request.extend_from_slice(&chunk[..count]);
    }
    let body = &request[header_end..body_end.min(request.len())];

    if method == "GET" && path == "/mcp" {
        if header_text.lines().any(|line| {
            line.split_once(':')
                .is_some_and(|(name, _)| name.eq_ignore_ascii_case("mcp-session-id"))
        }) {
            return respond(&mut stream, 405, "application/json", b"").await;
        }
        let response = format!(
            "HTTP/1.1 401 Unauthorized\r\nWWW-Authenticate: Bearer resource_metadata=\"{origin}/.well-known/oauth-protected-resource/mcp\"\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        );
        stream.write_all(response.as_bytes()).await?;
        return stream.shutdown().await;
    }
    if method == "GET" && path.starts_with("/.well-known/oauth-protected-resource") {
        let metadata = json!({
            "resource": format!("{origin}/mcp"),
            "authorization_servers": [origin],
        });
        return respond_json(&mut stream, 200, &metadata).await;
    }
    if method == "GET" && path.starts_with("/.well-known/oauth-authorization-server") {
        let metadata = json!({
            "issuer": origin,
            "authorization_endpoint": format!("{origin}/authorize"),
            "token_endpoint": format!("{origin}/token"),
            "registration_endpoint": format!("{origin}/register"),
            "response_types_supported": ["code"],
            "grant_types_supported": ["authorization_code", "refresh_token"],
            "code_challenge_methods_supported": ["S256"],
            "token_endpoint_auth_methods_supported": ["none"]
        });
        return respond_json(&mut stream, 200, &metadata).await;
    }
    if method == "POST" && path == "/register" {
        let body: Value = serde_json::from_slice(body).unwrap_or_default();
        assert_eq!(body["token_endpoint_auth_method"], "none");
        return respond_json(
            &mut stream,
            200,
            &json!({
                "client_id": "synthetic-client",
                "redirect_uris": body["redirect_uris"],
                "token_endpoint_auth_method": "none"
            }),
        )
        .await;
    }
    if method == "POST" && path == "/token" {
        let form = String::from_utf8_lossy(body);
        assert!(form.contains("grant_type=authorization_code"));
        assert!(form.contains("code=synthetic-authorization-code"));
        return respond_json(
            &mut stream,
            200,
            &json!({
                "access_token": ACCESS_TOKEN,
                "token_type": "Bearer",
                "expires_in": 3600,
                "refresh_token": "synthetic-oauth-refresh-token",
                "scope": ""
            }),
        )
        .await;
    }
    if method == "POST" && path == "/mcp" {
        let authorization = header_text.lines().find_map(|line| {
            let (name, value) = line.split_once(':')?;
            name.eq_ignore_ascii_case("authorization")
                .then(|| value.trim().to_owned())
        });
        *bearer_seen.lock().expect("capture lock") = authorization.clone();
        if authorization.as_deref() != Some(&format!("Bearer {ACCESS_TOKEN}")) {
            return respond(&mut stream, 401, "application/json", b"{}").await;
        }
        let message: Value = serde_json::from_slice(body).unwrap_or_default();
        let Some(id) = message.get("id").cloned() else {
            return respond(&mut stream, 202, "application/json", b"").await;
        };
        if message["method"] != "initialize" {
            return respond_json_with_session_id(
                &mut stream,
                &json!({
                    "jsonrpc": "2.0", "id": id,
                    "error": { "code": -32601, "message": "method not found" }
                }),
            )
            .await;
        }
        let protocol_version = message["params"]["protocolVersion"]
            .as_str()
            .unwrap_or("2025-11-25");
        let response = json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": {
                "protocolVersion": protocol_version,
                "capabilities": { "tools": {} },
                "serverInfo": { "name": "synthetic-oauth-server", "version": "0" }
            }
        });
        return respond_json_with_session_id(&mut stream, &response).await;
    }
    respond(&mut stream, 404, "application/json", b"{}").await
}

async fn respond_json(
    stream: &mut TokioTcpStream,
    status: u16,
    value: &Value,
) -> std::io::Result<()> {
    let bytes = serde_json::to_vec(value)
        .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))?;
    respond(stream, status, "application/json", &bytes).await
}

async fn respond_json_with_session_id(
    stream: &mut TokioTcpStream,
    value: &Value,
) -> std::io::Result<()> {
    let bytes = serde_json::to_vec(value)
        .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))?;
    let header = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nMcp-Session-Id: synthetic-oauth-session\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        bytes.len()
    );
    stream.write_all(header.as_bytes()).await?;
    stream.write_all(&bytes).await?;
    stream.shutdown().await
}

async fn respond(
    stream: &mut TokioTcpStream,
    status: u16,
    content_type: &str,
    body: &[u8],
) -> std::io::Result<()> {
    let reason = match status {
        200 => "OK",
        202 => "Accepted",
        401 => "Unauthorized",
        405 => "Method Not Allowed",
        _ => "Not Found",
    };
    let header = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    stream.write_all(header.as_bytes()).await?;
    stream.write_all(body).await?;
    stream.shutdown().await
}
