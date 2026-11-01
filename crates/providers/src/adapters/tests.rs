use super::{AnthropicAdapter, AuthError, CredentialSource, OpenAiAdapter, Secret};
use crate::{
    Capability, CapabilityAvailability, CapabilityRequirements, Provider,
    ProviderError, ProviderEvent, ProviderId, ProviderRequest, Route, RouteCapabilities, RouteId,
};
use futures_util::StreamExt;
use hull_core::{
    AttemptId, ContentBlock, Message, MessageId, Role,
    RunId, ToolSchema,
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
    ProviderRequest::new(
        RunId::new(),
        AttemptId::new(),
        route,
        messages,
        tools,
        Some(128),
    )
}



#[test]
fn anthropic_session_expiry_recommends_keychain_only_for_explicit_access_denial() {
    assert_eq!(
        super::anthropic::map_anthropic_session_expiry_error(
            super::AnthropicOAuthError::KeychainDenied,
        )
        .to_string(),
        "provider credential is unavailable; unlock Keychain or approve Hull access, then retry"
    );
    assert_eq!(
        super::anthropic::map_anthropic_session_expiry_error(super::AnthropicOAuthError::Other,)
            .to_string(),
        "provider credential state is unavailable"
    );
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



fn stalled_error_body_fixture() -> (String, mpsc::Sender<()>, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind stalled error fixture");
    let address = listener
        .local_addr()
        .expect("stalled error fixture address");
    let (release_sender, release_receiver) = mpsc::channel();
    let handle = thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept provider request");
        let _ = read_http_request(&mut stream);
        let _ = stream.write_all(
            b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 2\r\nConnection: keep-alive\r\n\r\nx",
        );
        let _ = stream.flush();
        let _ = release_receiver.recv_timeout(Duration::from_secs(5));
        // Cancellation may close the client connection before the fixture is released.
        let _ = stream.write_all(b"y");
        let _ = stream.flush();
    });
    (format!("http://{address}"), release_sender, handle)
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



fn event(data: &Value) -> String {
    format!("data: {data}\n\n")
}



#[tokio::test]
async fn messages_stream_ignores_unknown_events_and_content_blocks() {
    let stream_body = [
        json!({"type":"message_start","message":{"usage":{"input_tokens":1}}}),
        json!({"type":"ping"}),
        json!({"type":"future_event","payload":"must not surface"}),
        json!({"type":"content_block_start","index":0,"content_block":{"type":"server_tool_use","id":"srvtool_1","name":"search","input":{}}}),
        json!({"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":"{\"query\":\"hidden\"}"}}),
        json!({"type":"content_block_delta","index":0,"delta":{"type":"signature_delta","signature":"redacted"}}),
        json!({"type":"content_block_stop","index":0}),
        json!({"type":"content_block_start","index":1,"content_block":{"type":"text","text":""}}),
        json!({"type":"content_block_delta","index":1,"delta":{"type":"text_delta","text":"visible"}}),
        json!({"type":"content_block_stop","index":1}),
        json!({"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":1}}),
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
            request(endpoint, vec![text_message(Role::User, "hi")], Vec::new()),
            CancellationToken::new(),
        )
        .await
        .expect("HTTP response accepted");
    let events = stream.collect::<Vec<_>>().await;
    server.join().expect("fixture server joined");
    let events = events
        .into_iter()
        .collect::<Result<Vec<_>, _>>()
        .expect("unknown event and block extensions are ignored");

    assert!(matches!(
        events.as_slice(),
        [
            ProviderEvent::TextDelta(text),
            ProviderEvent::Usage(usage),
            ProviderEvent::Completed,
        ] if text == "visible"
            && usage.input == 1
            && usage.output == 1
            && usage.cache_read.is_none()
            && usage.cache_write.is_none()
            && usage.cache_write_details.is_none()
    ));
}





















#[tokio::test]
async fn anthropic_disabled_idle_timeout_still_obeys_explicit_cancellation() {
    let start = [
        json!({"type":"message_start","message":{"usage":{"input_tokens":1}}}),
        json!({"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}),
        json!({"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"before stall"}}),
    ]
    .into_iter()
    .map(|data| event(&data))
    .collect::<String>();
    let (endpoint, finish, server) = stalled_stream_fixture(&start);
    let adapter = AnthropicAdapter::new_with_idle_timeout(
        ProviderId::from("anthropic"),
        endpoint.clone(),
        Arc::new(FixtureCredentials),
        None,
    );
    let cancellation = CancellationToken::new();
    let mut stream = Box::pin(
        adapter
            .stream(
                request(endpoint, vec![text_message(Role::User, "hi")], Vec::new()),
                cancellation.clone(),
            )
            .await
            .expect("fixture response accepted"),
    );
    assert!(matches!(
        stream.next().await,
        Some(Ok(ProviderEvent::TextDelta(ref text))) if text == "before stall"
    ));
    cancellation.cancel();
    let cancelled = tokio::time::timeout(Duration::from_secs(1), stream.next())
        .await
        .expect("cancellation interrupts a quiet stream");
    finish.send(()).expect("release stalled fixture");
    server.join().expect("stalled fixture joins");

    assert!(matches!(cancelled, Some(Err(ProviderError::Cancelled))));
}

























#[tokio::test]
async fn anthropic_error_body_read_observes_adapter_cancellation() {
    let (endpoint, release_body, server) = stalled_error_body_fixture();
    let adapter = AnthropicAdapter::new(
        ProviderId::from("anthropic"),
        endpoint.clone(),
        Arc::new(FixtureCredentials),
    );
    let cancellation = CancellationToken::new();
    let task_cancellation = cancellation.clone();
    let request = request(endpoint, vec![text_message(Role::User, "hi")], Vec::new());
    let (admitted_sender, mut admitted_receiver) = tokio::sync::mpsc::unbounded_channel();
    let mut call = tokio::spawn(async move {
        super::shared::ERROR_BODY_READER_ADMITTED
            .scope(admitted_sender, async move {
                adapter.stream(request, task_cancellation).await
            })
            .await
    });

    tokio::time::timeout(Duration::from_secs(2), admitted_receiver.recv())
        .await
        .expect("adapter entered the error body reader")
        .expect("admission signal remains connected");
    cancellation.cancel();
    let result = tokio::time::timeout(Duration::from_millis(100), &mut call).await;
    let _ = release_body.send(());
    server.join().expect("stalled error fixture joined");
    assert!(matches!(result, Ok(Ok(Err(ProviderError::Cancelled)))));
}

#[tokio::test]
async fn openai_error_body_read_observes_adapter_cancellation() {
    let (endpoint, release_body, server) = stalled_error_body_fixture();
    let adapter = OpenAiAdapter::new(
        ProviderId::from("openai"),
        endpoint.clone(),
        Arc::new(FixtureCredentials),
    );
    let cancellation = CancellationToken::new();
    let request = request_with_route(
        route_for_provider(endpoint, "openai"),
        vec![text_message(Role::User, "hi")],
        Vec::new(),
    );
    let task_cancellation = cancellation.clone();
    let (admitted_sender, mut admitted_receiver) = tokio::sync::mpsc::unbounded_channel();
    let mut call = tokio::spawn(async move {
        super::shared::ERROR_BODY_READER_ADMITTED
            .scope(admitted_sender, async move {
                adapter.stream(request, task_cancellation).await
            })
            .await
    });

    tokio::time::timeout(Duration::from_secs(2), admitted_receiver.recv())
        .await
        .expect("adapter entered the error body reader")
        .expect("admission signal remains connected");
    cancellation.cancel();
    let result = tokio::time::timeout(Duration::from_millis(100), &mut call).await;
    let _ = release_body.send(());
    server.join().expect("stalled error fixture joined");
    assert!(matches!(result, Ok(Ok(Err(ProviderError::Cancelled)))));
}

#[tokio::test]
async fn cross_host_redirect_is_not_followed_or_forwarded_credentials_and_prompt() {
    let target_listener = TcpListener::bind("127.0.0.1:0").expect("bind target fixture");
    target_listener
        .set_nonblocking(true)
        .expect("set target fixture nonblocking");
    let target_address = target_listener
        .local_addr()
        .expect("target fixture address");
    let target_url = format!("http://localhost:{}/collect", target_address.port());
    let (forwarded_sender, forwarded_receiver) = mpsc::channel::<String>();
    let received = Arc::new(AtomicBool::new(false));
    let target_received = Arc::clone(&received);
    let target_server = thread::spawn(move || {
        while !target_received.load(Ordering::Relaxed) {
            match target_listener.accept() {
                Ok((mut stream, _)) => {
                    stream
                        .set_read_timeout(Some(Duration::from_secs(5)))
                        .expect("set target request timeout");
                    let request = read_http_request(&mut stream);
                    forwarded_sender
                        .send(String::from_utf8(request).expect("target request is UTF-8"))
                        .expect("send target request");
                    stream
                        .write_all(
                            b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                        )
                        .expect("reply to redirected request");
                    target_received.store(true, Ordering::Relaxed);
                }
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(1));
                }
                Err(error) => panic!("target fixture accept failed: {error}"),
            }
        }
    });
    let (endpoint, captured, server) = redirect_fixture(&target_url);
    let adapter = AnthropicAdapter::new(
        ProviderId::from("anthropic"),
        endpoint.clone(),
        Arc::new(FixtureCredentials),
    );
    let result = adapter
        .stream(
            request(
                endpoint,
                vec![text_message(Role::User, "private prompt marker")],
                Vec::new(),
            ),
            CancellationToken::new(),
        )
        .await;
    let Err(error) = result else {
        panic!("redirect response must be rejected");
    };
    server.join().expect("redirect fixture joined");
    let original_request = captured.recv().expect("captured original request");
    assert!(original_request.contains("x-api-key: test-key"));
    assert!(original_request.contains("private prompt marker"));
    assert_eq!(error, ProviderError::Protocol);
    received.store(true, Ordering::Relaxed);
    target_server.join().expect("target fixture joined");
    assert!(
        forwarded_receiver.try_recv().is_err(),
        "redirect target must not receive the request"
    );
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
async fn cancelled_request_is_not_sent() {
    let adapter = AnthropicAdapter::new(
        ProviderId::from("anthropic"),
        "http://127.0.0.1:1",
        Arc::new(FixtureCredentials),
    );
    let cancellation = CancellationToken::new();
    cancellation.cancel();
    let result = adapter
        .stream(
            request(
                "http://127.0.0.1:1".to_owned(),
                vec![text_message(Role::User, "hi")],
                Vec::new(),
            ),
            cancellation,
        )
        .await;
    let Err(error) = result else {
        panic!("pre-cancelled request must not produce a stream");
    };
    assert_eq!(error, ProviderError::Cancelled);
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

#[test]
fn credential_lookup_error_keeps_its_source_without_leaking_it_to_debug_or_display() {
    let marker = "private credential source";
    let error = AuthError::with_source(std::io::Error::other(marker));

    assert_eq!(error.to_string(), "credential unavailable (key_REDACTED)");
    assert!(!format!("{error:?}").contains(marker));
    assert_eq!(
        std::error::Error::source(&error)
            .expect("original source")
            .to_string(),
        marker
    );
}
