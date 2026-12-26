//! The loopback provider and browser that adapter tests talk to.

use crate::{
    CredentialRef, Provider, ProviderError, ProviderEvent, ProviderRequest,
    adapters::{AuthError, CredentialSource, Secret},
};
use futures_util::StreamExt;
use hull_core::{ContentHash, ToolSchema};
use serde_json::{Value, json};
use std::{
    io::{Read, Write},
    net::TcpListener,
    thread::{self, JoinHandle},
    time::Duration,
};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio_util::sync::CancellationToken;

pub(in crate::adapters) struct FixtureKey;

impl CredentialSource for FixtureKey {
    fn resolve(&self, _reference: &CredentialRef) -> Result<Secret, AuthError> {
        Ok(Secret::new("fixture-key"))
    }
}

pub(in crate::adapters) fn reply(status: &str, headers: &str, body: &str) -> String {
    format!(
        "HTTP/1.1 {status}\r\n{headers}content-length: {}\r\nconnection: close\r\n\r\n{body}",
        body.len()
    )
}

pub(in crate::adapters) fn ok(body: &str) -> String {
    reply("200 OK", "", body)
}

fn read_request(socket: &mut impl Read) -> String {
    let mut bytes = Vec::new();
    let mut chunk = [0_u8; 4096];
    loop {
        let count = socket.read(&mut chunk).expect("read request");
        assert_ne!(count, 0, "request closed before complete");
        bytes.extend_from_slice(&chunk[..count]);
        let Some(end) = bytes.windows(4).position(|window| window == b"\r\n\r\n") else {
            continue;
        };
        let length = String::from_utf8_lossy(&bytes[..end])
            .lines()
            .find_map(|line| {
                let (name, value) = line.split_once(':')?;
                name.eq_ignore_ascii_case("content-length")
                    .then(|| value.trim().parse::<usize>().ok())?
            })
            .unwrap_or(0);
        if bytes.len() >= end + 4 + length {
            return String::from_utf8_lossy_owned(bytes);
        }
    }
}

/// Answers `count` connections in turn and returns what they sent. An empty reply closes the
/// connection unanswered.
pub(in crate::adapters) fn serve_with(
    count: usize,
    mut respond: impl FnMut(usize, &str) -> String + Send + 'static,
) -> (String, JoinHandle<Vec<String>>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind fixture");
    let endpoint = format!("http://{}", listener.local_addr().expect("fixture address"));
    let server = thread::spawn(move || {
        (0..count)
            .map(|index| {
                let (mut socket, _) = listener.accept().expect("accept request");
                socket
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .expect("set read timeout");
                let request = read_request(&mut socket);
                let reply = respond(index, &request);
                // The client may stop reading early, as it does past a size limit.
                let _written = socket.write_all(reply.as_bytes());
                request
            })
            .collect()
    });
    (endpoint, server)
}

pub(in crate::adapters) fn serve(replies: Vec<String>) -> (String, JoinHandle<Vec<String>>) {
    serve_with(replies.len(), move |index, _| replies[index].clone())
}

pub(in crate::adapters) fn body(request: &str) -> Value {
    let (_, body) = request.split_once("\r\n\r\n").expect("request body");
    serde_json::from_str(body).expect("JSON request body")
}

pub(in crate::adapters) fn sse(events: &[Value]) -> String {
    events
        .iter()
        .map(|event| format!("data: {event}\n\n"))
        .collect()
}

pub(in crate::adapters) fn tool(name: &str) -> ToolSchema {
    ToolSchema {
        name: name.to_owned(),
        version: 1,
        schema: json!({"type":"object"}),
        schema_hash: ContentHash::sha256(name.as_bytes()),
    }
}

/// Every event of a stream that opened.
pub(in crate::adapters) async fn events(
    provider: &dyn Provider,
    request: ProviderRequest,
) -> Vec<Result<ProviderEvent, ProviderError>> {
    provider
        .stream(request, CancellationToken::new())
        .await
        .expect("stream opens")
        .collect()
        .await
}

/// Sends the browser's redirect to a waiting sign-in and returns the page it was given.
pub(in crate::adapters) async fn redirect(port: u16, host: &str, query: &str) -> String {
    let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .expect("connect callback");
    let path = if port == 1455 {
        "/auth/callback"
    } else {
        "/callback"
    };
    let request = format!(
        "GET {path}?{query} HTTP/1.1\r\nHost: {host}:{port}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
    );
    stream
        .write_all(request.as_bytes())
        .await
        .expect("write callback");
    let mut response = String::new();
    stream
        .read_to_string(&mut response)
        .await
        .expect("read callback response");
    response
}
