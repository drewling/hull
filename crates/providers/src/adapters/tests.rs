use super::{AnthropicAdapter, AuthError, CredentialSource, OpenAiAdapter, Secret};
use crate::{
    Capability, CapabilityAvailability, CapabilityRequirements, Provider, ProviderEffort,
    ProviderError, ProviderEvent, ProviderId, ProviderRequest, Route, RouteCapabilities, RouteId,
};
use futures_util::StreamExt;
use hull_core::{
    ContentBlock, ContentHash, EffectId, Message, MessageId, ProviderCallId, Role, ToolCall,
    ToolCallId, ToolOutcome, ToolResult, ToolSchema,
};
use serde_json::{Value, json};
use std::{
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};
use tokio_util::sync::CancellationToken;

struct FixtureCredentials;

impl CredentialSource for FixtureCredentials {
    fn resolve(&self, _reference: &crate::CredentialRef) -> Result<Secret, AuthError> {
        Ok(Secret::new("test-key"))
    }
}

fn route(endpoint: String) -> Route {
    route_for_provider(endpoint, "anthropic")
}

fn route_for_provider(endpoint: String, provider: &str) -> Route {
    Route::new(
        RouteId::from("anthropic-test"),
        crate::ProviderId::from(provider),
        endpoint,
        "claude-test-model",
        Some(crate::CredentialRef::from("fixture")),
        RouteCapabilities {
            required: [Capability::Streaming]
                .into_iter()
                .collect::<CapabilityRequirements>(),
            available: [Capability::Streaming, Capability::ToolCalls]
                .into_iter()
                .collect::<CapabilityAvailability>(),
        },
    )
}

fn request(endpoint: String, messages: Vec<Message>, tools: Vec<ToolSchema>) -> ProviderRequest {
    request_with_route(route(endpoint), messages, tools)
}

fn request_with_route(
    route: Route,
    messages: Vec<Message>,
    tools: Vec<ToolSchema>,
) -> ProviderRequest {
    ProviderRequest::new(route, messages, tools, Some(128))
}

#[test]
fn anthropic_request_maps_effort_and_output_cap() {
    let input = request(
        "https://api.anthropic.com".into(),
        vec![text_message(Role::User, "hi")],
        Vec::new(),
    )
    .with_effort(Some(ProviderEffort::Low));

    let body = super::anthropic::request_body(&input).expect("valid Anthropic request");

    assert_eq!(body["output_config"]["effort"], "low");
    assert_eq!(body["max_tokens"], 128);
}

fn text_message(role: Role, text: &str) -> Message {
    Message::new(
        MessageId::new(),
        role,
        vec![ContentBlock::Text {
            text: text.to_owned(),
        }],
    )
}

fn fixture(
    status: &str,
    body: String,
    retry_after: Option<&str>,
) -> (String, mpsc::Receiver<String>, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind local fixture");
    let address = listener.local_addr().expect("fixture address");
    let (sender, receiver) = mpsc::channel();
    let status = status.to_owned();
    let retry_after = retry_after.map(str::to_owned);
    let handle = thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept provider request");
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .expect("set fixture read timeout");
        let request_bytes = read_http_request(&mut stream);
        sender
            .send(String::from_utf8(request_bytes).expect("HTTP request is UTF-8"))
            .expect("send captured request");
        let retry_header = retry_after
            .as_deref()
            .map_or(String::new(), |value| format!("Retry-After: {value}\r\n"));
        write!(
            stream,
            "HTTP/1.1 {status}\r\nContent-Type: text/event-stream\r\n{retry_header}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
        .expect("write fixture response");
        stream.flush().expect("flush fixture response");
    });
    (format!("http://{address}"), receiver, handle)
}

fn partial_error_body_fixture() -> (String, mpsc::Sender<()>, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind partial error fixture");
    let address = listener
        .local_addr()
        .expect("partial error fixture address");
    let (shutdown_sender, shutdown_receiver) = mpsc::channel();
    let handle = thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept provider request");
        let _ = read_http_request(&mut stream);
        let body = vec![b'x'; 64 * 1024];
        write!(
            stream,
            "HTTP/1.1 400 Bad Request\r\nContent-Length: {}\r\nConnection: keep-alive\r\n\r\n",
            body.len() * 2
        )
        .expect("write incomplete error response headers");
        stream
            .write_all(&body)
            .expect("write initial error response body");
        stream.flush().expect("flush initial error response body");
        let _ = shutdown_receiver.recv();
    });
    (format!("http://{address}"), shutdown_sender, handle)
}

fn stalled_stream_fixture(data: &str) -> (String, mpsc::Sender<()>, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind stalled stream fixture");
    let address = listener
        .local_addr()
        .expect("stalled stream fixture address");
    let data = data.to_owned();
    let (finish, wait_for_finish) = mpsc::channel();
    let handle = thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept stalled stream request");
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .expect("set stalled fixture read timeout");
        let _request = read_http_request(&mut stream);
        write!(
            stream,
            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\nConnection: keep-alive\r\n\r\n{:X}\r\n{data}\r\n",
            data.len()
        )
        .expect("write initial SSE chunk");
        stream.flush().expect("flush initial SSE chunk");
        wait_for_finish
            .recv_timeout(Duration::from_secs(5))
            .expect("wait for timeout assertion");
    });
    (format!("http://{address}"), finish, handle)
}

fn redirect_fixture(target: &str) -> (String, mpsc::Receiver<String>, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind redirect fixture");
    let address = listener.local_addr().expect("redirect fixture address");
    let target = target.to_owned();
    let (sender, receiver) = mpsc::channel();
    let handle = thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept redirect request");
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .expect("set redirect fixture read timeout");
        let request_bytes = read_http_request(&mut stream);
        sender
            .send(String::from_utf8(request_bytes).expect("HTTP request is UTF-8"))
            .expect("send captured request");
        write!(
            stream,
            "HTTP/1.1 307 Temporary Redirect\r\nLocation: {target}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        )
        .expect("write redirect response");
        stream.flush().expect("flush redirect response");
    });
    (format!("http://{address}"), receiver, handle)
}

fn read_http_request(stream: &mut TcpStream) -> Vec<u8> {
    let mut request = Vec::new();
    let mut chunk = [0_u8; 4096];
    loop {
        let count = stream.read(&mut chunk).expect("read request bytes");
        assert_ne!(count, 0, "request ended before headers/body complete");
        request.extend_from_slice(&chunk[..count]);
        if let Some(header_end) = request.windows(4).position(|window| window == b"\r\n\r\n") {
            let header_text = String::from_utf8_lossy(&request[..header_end]);
            let content_length = header_text
                .lines()
                .find_map(|line| {
                    let (name, value) = line.split_once(':')?;
                    name.eq_ignore_ascii_case("content-length")
                        .then(|| value.trim().parse::<usize>().expect("valid content length"))
                })
                .unwrap_or(0);
            let request_end = header_end + 4 + content_length;
            if request.len() >= request_end {
                request.truncate(request_end);
                return request;
            }
        }
    }
}

fn watch_for_request(
    listener: TcpListener,
) -> (mpsc::Receiver<Option<String>>, thread::JoinHandle<()>) {
    listener
        .set_nonblocking(true)
        .expect("set request watcher nonblocking");
    let (sender, receiver) = mpsc::channel();
    let handle = thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_millis(250);
        loop {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    stream
                        .set_nonblocking(false)
                        .expect("set accepted request socket blocking");
                    stream
                        .set_read_timeout(Some(Duration::from_secs(5)))
                        .expect("set request watcher read timeout");
                    let request = read_http_request(&mut stream);
                    stream
                        .write_all(
                            b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                        )
                        .expect("respond to unexpected request");
                    sender
                        .send(Some(
                            String::from_utf8(request).expect("HTTP request is UTF-8"),
                        ))
                        .expect("send observed request");
                    return;
                }
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    if Instant::now() >= deadline {
                        sender.send(None).expect("send no-request observation");
                        return;
                    }
                    thread::sleep(Duration::from_millis(1));
                }
                Err(error) => panic!("request watcher accept failed: {error}"),
            }
        }
    });
    (receiver, handle)
}

fn event(data: &Value) -> String {
    format!("data: {data}\n\n")
}

mod errors;
mod stream;
mod tool_calls;
