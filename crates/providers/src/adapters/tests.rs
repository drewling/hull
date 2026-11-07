#[path = "tests/request_errors.rs"]
mod request_errors;
#[path = "tests/streaming.rs"]
mod streaming;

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

#[tokio::test]
async fn tool_calls_with_no_or_empty_arguments_complete_as_empty_objects() {
    let stream_body = [
        json!({"type":"message_start","message":{"usage":{"input_tokens":2}}}),
        json!({"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"toolu_no_args","name":"no_args","input":{}}}),
        json!({"type":"content_block_stop","index":0}),
        json!({"type":"content_block_start","index":1,"content_block":{"type":"tool_use","id":"toolu_empty_delta","name":"empty_delta","input":{}}}),
        json!({"type":"content_block_delta","index":1,"delta":{"type":"input_json_delta","partial_json":""}}),
        json!({"type":"content_block_stop","index":1}),
        json!({"type":"message_delta","usage":{"output_tokens":1}}),
        json!({"type":"message_stop"}),
    ]
    .into_iter()
    .map(|data| event(&data))
    .collect::<String>();
    let (endpoint, _captured, server) = fixture("200 OK", stream_body, None);
    let adapter = AnthropicAdapter::new(
        ProviderId::from("anthropic"),
        endpoint.clone(),
        Arc::new(FixtureCredentials),
    );
    let stream = adapter
        .stream(
            request(
                endpoint,
                vec![text_message(Role::User, "run tools")],
                vec![
                    ToolSchema {
                        name: "no_args".to_owned(),
                        version: 1,
                        schema: json!({"type":"object"}),
                        schema_hash: ContentHash::sha256(b"no_args"),
                    },
                    ToolSchema {
                        name: "empty_delta".to_owned(),
                        version: 1,
                        schema: json!({"type":"object"}),
                        schema_hash: ContentHash::sha256(b"empty_delta"),
                    },
                ],
            ),
            CancellationToken::new(),
        )
        .await
        .expect("stream opened");
    let events = stream
        .collect::<Vec<_>>()
        .await
        .into_iter()
        .collect::<Result<Vec<_>, _>>()
        .expect("empty arguments accepted");
    server.join().expect("fixture server joined");
    let completed = events
        .iter()
        .filter_map(|event| match event {
            ProviderEvent::ToolCallComplete {
                provider_call_id,
                arguments,
                ..
            } => Some((provider_call_id.as_str(), arguments)),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(completed.len(), 2);
    assert_eq!(completed[0], ("toolu_no_args", &json!({})));
    assert_eq!(completed[1], ("toolu_empty_delta", &json!({})));
}

#[tokio::test]
async fn cancellation_discards_already_buffered_events_and_emits_only_cancelled() {
    let stream_body = [
        json!({"type":"message_start","message":{"usage":{"input_tokens":2}}}),
        json!({"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}),
        json!({"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"first"}}),
        json!({"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"second"}}),
        json!({"type":"content_block_stop","index":0}),
        json!({"type":"message_delta","usage":{"output_tokens":2}}),
        json!({"type":"message_stop"}),
    ]
    .into_iter()
    .map(|data| event(&data))
    .collect::<String>();
    let (endpoint, _captured, server) = fixture("200 OK", stream_body, None);
    let adapter = AnthropicAdapter::new(
        ProviderId::from("anthropic"),
        endpoint.clone(),
        Arc::new(FixtureCredentials),
    );
    let cancellation = CancellationToken::new();
    let mut stream = adapter
        .stream(
            request(
                endpoint,
                vec![text_message(Role::User, "cancel me")],
                Vec::new(),
            ),
            cancellation.clone(),
        )
        .await
        .expect("stream opened");
    assert!(matches!(
        stream.next().await,
        Some(Ok(ProviderEvent::TextDelta(text))) if text == "first"
    ));
    cancellation.cancel();
    assert!(matches!(
        stream.next().await,
        Some(Err(ProviderError::Cancelled))
    ));
    assert!(stream.next().await.is_none());
    server.join().expect("fixture server joined");
}

#[tokio::test]
async fn malformed_or_truncated_stream_fails_as_protocol_error() {
    let (endpoint, _captured, server) = fixture(
        "200 OK",
        "data: {\"type\":\"message_start\",\"message\":{\"usage\":{\"input_tokens\":1}}}\n"
            .to_owned(),
        None,
    );
    let adapter = AnthropicAdapter::new(
        ProviderId::from("anthropic"),
        endpoint.clone(),
        Arc::new(FixtureCredentials),
    );
    let stream = adapter
        .stream(
            request(endpoint, vec![text_message(Role::User, "hi")], Vec::new()),
            CancellationToken::new(),
        )
        .await
        .expect("stream opened");
    let events = stream.collect::<Vec<_>>().await;
    server.join().expect("fixture server joined");
    assert!(matches!(events.as_slice(), [Err(ProviderError::Protocol)]));
}

#[tokio::test]
async fn tool_results_reuse_the_native_anthropic_tool_use_id() {
    let call_id = ToolCallId::new();
    let call = ToolCall::new(call_id, "lookup", json!({"q":"x"}))
        .expect("valid tool call")
        .with_provider_call_id(ProviderCallId::new("toolu_kept").expect("nonempty provider ID"));
    let result = ToolResult::new(
        call_id,
        Some(EffectId::new()),
        ToolOutcome::Success {
            content: vec![ContentBlock::Text {
                text: "found".to_owned(),
            }],
        },
    );
    let input = request(
        "http://127.0.0.1:1".to_owned(),
        vec![
            Message::new(
                MessageId::new(),
                Role::Assistant,
                vec![ContentBlock::ToolCall(call)],
            ),
            Message::new(
                MessageId::new(),
                Role::Tool,
                vec![ContentBlock::ToolResult(result)],
            ),
        ],
        Vec::new(),
    );
    let body = super::anthropic::request_body(&input).expect("valid tool round trip");
    assert_eq!(body["messages"][0]["content"][0]["id"], "toolu_kept");
    assert_eq!(
        body["messages"][1]["content"][0]["tool_use_id"],
        "toolu_kept"
    );
}

#[tokio::test]
async fn credential_error_is_redacted_and_does_not_send_request() {
    struct Missing;
    impl CredentialSource for Missing {
        fn resolve(&self, _reference: &crate::CredentialRef) -> Result<Secret, AuthError> {
            Err(AuthError::unavailable())
        }
    }
    let adapter = AnthropicAdapter::new(
        ProviderId::from("anthropic"),
        "http://127.0.0.1:1",
        Arc::new(Missing),
    );
    let result = adapter
        .stream(
            request(
                "http://127.0.0.1:1".to_owned(),
                vec![text_message(Role::User, "hi")],
                Vec::new(),
            ),
            CancellationToken::new(),
        )
        .await;
    let Err(error) = result else {
        panic!("expected provider error");
    };
    assert_eq!(error, ProviderError::Authentication);
    assert!(
        AuthError::unavailable()
            .to_string()
            .contains("key_REDACTED")
    );
}
