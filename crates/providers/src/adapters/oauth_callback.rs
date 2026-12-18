//! Loopback redirect listener shared by the `OpenAI` and Anthropic sign-in flows.

use hull_core::oauth_callback::{CONNECTION_TIMEOUT, Header, MAX_ATTEMPTS};
use std::time::Duration;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    time::timeout,
};
use url::Url;

const CALLBACK_TIMEOUT: Duration = Duration::from_secs(300);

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
        for _ in 0..MAX_ATTEMPTS {
            let (stream, address) = listener.accept().await.ok()?;
            if !address.ip().is_loopback() {
                continue;
            }
            if let Ok(Ok(callback)) =
                timeout(CONNECTION_TIMEOUT, parse_callback(stream, redirect_uri)).await
            {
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
    let reply = hull_core::sign_in_page::sign_in_response(parsed.is_ok());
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
    let mut header = Header::default();
    let mut buffer = [0; 1024];
    loop {
        let n = stream.read(&mut buffer).await.map_err(|_| ())?;
        if let std::ops::ControlFlow::Break(head) = header.push(&buffer[..n]) {
            return parse_request(head.ok_or(())?, redirect_uri).ok_or(());
        }
    }
}

fn parse_request(head: &str, redirect_uri: &str) -> Option<Callback> {
    let (method, target, version) = hull_core::oauth_callback::request_line(head)?;
    let lines = head.split("\r\n").skip(1);
    if method != "GET" || version != "HTTP/1.1" || target.starts_with("//") {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn idle_browser_connection_leaves_room_for_redirect() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let _idle = tokio::net::TcpStream::connect(address).await.unwrap();
        let mut redirect = tokio::net::TcpStream::connect(address).await.unwrap();
        redirect
            .write_all(
                format!("GET /callback?code=test&state=valid HTTP/1.1\r\nHost: {address}\r\n\r\n")
                    .as_bytes(),
            )
            .await
            .unwrap();
        let uri = format!("http://{address}/callback");
        let callback = timeout(Duration::from_secs(3), wait_for_callback(listener, &uri))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(callback.state, "valid");
    }
}
