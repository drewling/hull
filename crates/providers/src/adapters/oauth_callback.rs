//! Loopback redirect listener shared by the `OpenAI` and Anthropic sign-in flows.

use std::time::Duration;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    time::timeout,
};
use url::Url;

const CALLBACK_TIMEOUT: Duration = Duration::from_secs(300);
const MAX_CALLBACK_BYTES: usize = 8 * 1024;
const MAX_CALLBACK_ATTEMPTS: usize = 5;

pub(super) struct Callback {
    pub(super) state: String,
    pub(super) code: Option<String>,
    pub(super) client_id: Option<String>,
    pub(super) error: Option<String>,
}

/// Accepts loopback connections until one is a valid redirect to `redirect_uri`.
/// `None` means the wait timed out or too many bad requests arrived.
pub(super) async fn wait_for_callback(
    listener: TcpListener,
    redirect_uri: &str,
) -> Option<Callback> {
    timeout(CALLBACK_TIMEOUT, async move {
        for _ in 0..MAX_CALLBACK_ATTEMPTS {
            let (stream, address) = listener.accept().await.ok()?;
            if !address.ip().is_loopback() {
                continue;
            }
            if let Ok(callback) = parse_callback(stream, redirect_uri).await {
                return Some(callback);
            }
        }
        None
    })
    .await
    .ok()
    .flatten()
}

/// Answers one connection and returns its callback when valid.
pub(super) async fn parse_callback(
    mut stream: TcpStream,
    redirect_uri: &str,
) -> Result<Callback, ()> {
    let parsed = parse_callback_request(&mut stream, redirect_uri).await;
    let (status, message) = if parsed.is_ok() {
        ("200 OK", "Hull sign-in received. Return to Hull.")
    } else {
        ("400 Bad Request", "Sign-in request rejected.")
    };
    let reply = format!(
        "HTTP/1.1 {status}\r\ncontent-type: text/plain; charset=utf-8\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{message}",
        message.len()
    );
    if let Err(error) = stream.write_all(reply.as_bytes()).await {
        tracing::warn!(kind = ?error.kind(), "could not send sign-in callback response");
    }
    parsed
}

/// Reads one request and accepts only `GET <redirect path>` with the exact loopback host,
/// no body, and at most one value for each query key.
async fn parse_callback_request(
    stream: &mut TcpStream,
    redirect_uri: &str,
) -> Result<Callback, ()> {
    let mut request = Vec::new();
    let mut chunk = [0_u8; 1024];
    let header_end = loop {
        if let Some(end) = request.windows(4).position(|window| window == b"\r\n\r\n") {
            break end;
        }
        let room = (MAX_CALLBACK_BYTES - request.len()).min(chunk.len());
        if room == 0 {
            return Err(());
        }
        match stream.read(&mut chunk[..room]).await {
            Ok(count) if count > 0 => request.extend_from_slice(&chunk[..count]),
            _ => return Err(()),
        }
    };
    if header_end + 4 != request.len() {
        return Err(());
    }
    parse_request(&request[..header_end], redirect_uri).ok_or(())
}

fn parse_request(head: &[u8], redirect_uri: &str) -> Option<Callback> {
    let head = std::str::from_utf8(head).ok()?;
    let mut lines = head.split("\r\n");
    let first: Vec<_> = lines.next()?.split_ascii_whitespace().collect();
    let [method, target, version] = first.as_slice() else {
        return None;
    };
    if *method != "GET" || *version != "HTTP/1.1" || target.starts_with("//") {
        return None;
    }
    let redirect = Url::parse(redirect_uri).ok()?;
    let expected_host = format!("{}:{}", redirect.host_str()?, redirect.port()?);
    let (mut host, mut content_length) = (false, false);
    for line in lines {
        let (name, value) = line.split_once(':')?;
        let value = value.trim();
        if name.eq_ignore_ascii_case("host") {
            if host || !value.eq_ignore_ascii_case(&expected_host) {
                return None;
            }
            host = true;
        } else if name.eq_ignore_ascii_case("content-length") {
            if content_length || value.parse::<u64>().ok() != Some(0) {
                return None;
            }
            content_length = true;
        } else if name.eq_ignore_ascii_case("transfer-encoding") {
            return None;
        }
    }
    let url = redirect.join(target).ok()?;
    if !host
        || url.scheme() != redirect.scheme()
        || url.host_str() != redirect.host_str()
        || url.port() != redirect.port()
        || url.path() != redirect.path()
    {
        return None;
    }
    let (mut state, mut code, mut client_id, mut error) = (None, None, None, None);
    for (key, value) in url.query_pairs() {
        let slot = match key.as_ref() {
            "state" => &mut state,
            "code" => &mut code,
            "client_id" => &mut client_id,
            "error" => &mut error,
            _ => continue,
        };
        if slot.replace(value.into_owned()).is_some() {
            return None;
        }
    }
    let present = |value: Option<String>| value.filter(|value| !value.trim().is_empty());
    Some(Callback {
        state: present(state)?,
        code: present(code),
        client_id: present(client_id),
        error,
    })
}
