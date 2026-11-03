use super::{AnthropicAdapter, AuthError, CredentialSource, OpenAiAdapter, Secret};
use crate::{
    Capability, CapabilityAvailability, CapabilityRequirements, Provider, ProviderEffort,
    ProviderError, ProviderEvent, ProviderId, ProviderRequest, Route, RouteCapabilities, RouteId,
};
use futures_util::StreamExt;
use hull_core::{
    AttemptId, ContentBlock, ContentHash, EffectId, Message, MessageId, ProviderCallId, Role,
    RunId, ToolCall, ToolCallId, ToolOutcome, ToolResult, ToolSchema,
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

#[test]
fn anthropic_request_uses_a_higher_default_for_canonical_models() {
    let mut route = route("https://api.anthropic.com".into());
    route.model = "claude-haiku-5-5".into();
    let input = ProviderRequest::new(
        RunId::new(),
        AttemptId::new(),
        route,
        vec![text_message(Role::User, "hi")],
        Vec::new(),
        None,
    );

    let body = super::anthropic::request_body(&input).expect("valid Anthropic request");

    assert_eq!(body["max_tokens"], 16_384);
}

#[test]
fn anthropic_requests_enable_ephemeral_prompt_caching() {
    let input = request(
        "https://api.anthropic.com".into(),
        vec![
            text_message(Role::System, "stable instructions"),
            text_message(Role::User, "hi"),
        ],
        Vec::new(),
    );

    let body = super::anthropic::request_body(&input).expect("valid Anthropic request");

    assert_eq!(body["cache_control"], json!({ "type": "ephemeral" }));
    assert_eq!(body["system"][0]["text"], "stable instructions");
    assert_eq!(body["messages"][0]["content"][0]["text"], "hi");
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
async fn messages_stream_maps_text_tool_call_native_id_usage_and_headers() {
    let stream_body = [
        json!({"type":"message_start","message":{"usage":{"input_tokens":5,"cache_read_input_tokens":2,"cache_creation_input_tokens":1}}}),
        json!({"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"toolu_native_12","name":"lookup","input":{}}}),
        json!({"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":"{\"query\":"}}),
        json!({"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":"\"hi\"}"}}),
        json!({"type":"content_block_stop","index":0}),
        json!({"type":"content_block_start","index":1,"content_block":{"type":"text","text":""}}),
        json!({"type":"content_block_delta","index":1,"delta":{"type":"text_delta","text":"Done"}}),
        json!({"type":"content_block_stop","index":1}),
        json!({"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"input_tokens":7,"output_tokens":3,"cache_read_input_tokens":4,"cache_creation_input_tokens":2,"cache_creation":{"ephemeral_5m_input_tokens":1,"ephemeral_1h_input_tokens":1}}}),
        json!({"type":"message_stop"}),
    ]
    .into_iter()
    .map(|data| event(&data))
    .collect::<String>();
    let (endpoint, captured, server) = fixture("200 OK", stream_body, None);
    let adapter = AnthropicAdapter::new(
        ProviderId::from("anthropic"),
        endpoint.clone(),
        Arc::new(FixtureCredentials),
    );
    let tool = ToolSchema {
        name: "lookup".to_owned(),
        version: 1,
        schema: json!({"type":"object","properties":{"query":{"type":"string"}}}),
        schema_hash: ContentHash::sha256(b"lookup-schema"),
    };
    let request = request(
        endpoint,
        vec![text_message(Role::User, "search")],
        vec![tool],
    );
    let provider_stream = adapter
        .stream(request, CancellationToken::new())
        .await
        .expect("HTTP response accepted");
    let events = provider_stream
        .collect::<Vec<_>>()
        .await
        .into_iter()
        .collect::<Result<Vec<_>, _>>()
        .expect("stream events parse");
    server.join().expect("fixture server joined");

    let request = captured.recv().expect("captured HTTP request");
    let lower_headers = request.to_ascii_lowercase();
    assert!(lower_headers.contains("x-api-key: test-key"));
    assert!(lower_headers.contains("anthropic-version: 2023-06-01"));
    let request_body = request.split_once("\r\n\r\n").expect("HTTP body").1;
    let request_json: Value =
        serde_json::from_str(request_body).expect("valid Messages request JSON");
    assert_eq!(request_json["model"], "claude-test-model");
    assert_eq!(request_json["max_tokens"], 128);
    assert_eq!(request_json["stream"], true);
    assert_eq!(request_json["tools"][0]["name"], "lookup");

    assert!(
        events
            .iter()
            .any(|item| matches!(item, ProviderEvent::TextDelta(text) if text == "Done"))
    );
    assert!(events.iter().any(|item| matches!(item,
        ProviderEvent::ToolCallStarted { provider_call_id, name, .. }
            if provider_call_id.as_str() == "toolu_native_12" && name == "lookup"
    )));
    assert!(events.iter().any(|item| matches!(item,
        ProviderEvent::ToolCallComplete { provider_call_id, arguments, .. }
            if provider_call_id.as_str() == "toolu_native_12" && *arguments == json!({"query":"hi"})
    )));
    assert!(events.iter().any(|item| matches!(item,
        ProviderEvent::Usage(usage)
            if usage.input == 7
                && usage.output == 3
                && usage.cache_read == Some(4)
                && usage.cache_write == Some(2)
                && usage.cache_write_details.as_ref().is_some_and(|details|
                    matches!(details, hull_core::CacheWriteDetails::Anthropic {
                        cache_write_5m: Some(1), cache_write_1h: Some(1)
                    }))
    )));
    assert!(matches!(events.last(), Some(ProviderEvent::Completed)));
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
async fn messages_stream_protocol_diagnostic_contains_only_safe_event_tokens() {
    let secret_payload = "do-not-log-this-tool-argument";
    let stream_body = [
        json!({"type":"message_start","message":{"usage":{"input_tokens":1}}}),
        json!({"type":"content_block_delta","index":7,"delta":{"type":"input_json_delta","partial_json":secret_payload}}),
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

    let error = events
        .into_iter()
        .find_map(Result::err)
        .expect("invalid tool delta reports a protocol diagnostic");
    let ProviderError::ProtocolDiagnostic { diagnostic, .. } = &error else {
        panic!("expected a protocol diagnostic");
    };
    assert_eq!(diagnostic.http_status, Some(200));
    assert_eq!(diagnostic.error_type, None);
    assert_eq!(diagnostic.event_type, "content_block_delta");
    assert_eq!(diagnostic.block_type, None);
    assert_eq!(diagnostic.delta_type, Some("input_json_delta"));
    assert_eq!(
        diagnostic.event_types.as_ref(),
        ["message_start", "content_block_delta"]
    );
    assert_eq!(diagnostic.open_tool_blocks, 0);
    assert_eq!(diagnostic.stop_reason, None);
    assert!(!diagnostic.stop_seen);
    assert!(!error.to_string().contains(secret_payload));
}

#[tokio::test]
async fn malformed_anthropic_tool_start_reports_redacted_shape_flags() {
    let private_id = "toolu-private-id";
    let private_name = "private_unrecognized_tool";
    let stream_body = [
        json!({"type":"message_start","message":{"usage":{"input_tokens":1}}}),
        json!({"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":private_id,"name":private_name,"input":{}}}),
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
    let tool = ToolSchema {
        name: "lookup".to_owned(),
        version: 1,
        schema: json!({"type":"object"}),
        schema_hash: ContentHash::sha256(b"lookup"),
    };

    let stream = adapter
        .stream(
            request(endpoint, vec![text_message(Role::User, "find")], vec![tool]),
            CancellationToken::new(),
        )
        .await
        .expect("HTTP response accepted");
    let events = stream.collect::<Vec<_>>().await;
    server.join().expect("fixture server joined");
    let error = events
        .into_iter()
        .find_map(Result::err)
        .expect("unrecognized tool name reports a protocol diagnostic");
    let ProviderError::ProtocolDiagnostic { diagnostic, .. } = &error else {
        panic!("expected a protocol diagnostic");
    };
    assert_eq!(diagnostic.event_type, "content_block_start");
    assert_eq!(
        diagnostic.anthropic_tool_use_start,
        Some(crate::AnthropicToolUseStartDiagnostic {
            index: crate::AnthropicToolIndexShape::Valid,
            id: crate::AnthropicToolIdShape::NonEmpty,
            name: crate::AnthropicToolNameMatch::NotRequested,
        })
    );
    let formatted = [error.to_string(), format!("{error:?}")];
    for text in &formatted {
        assert!(!text.contains(private_id));
        assert!(!text.contains(private_name));
    }
}

#[tokio::test]
async fn malformed_anthropic_tool_start_records_invalid_index_and_empty_id() {
    let stream_body = [
        json!({"type":"message_start","message":{"usage":{"input_tokens":1}}}),
        json!({"type":"content_block_start","index":"invalid","content_block":{"type":"tool_use","id":"","name":"lookup","input":{}}}),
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
    let tool = ToolSchema {
        name: "lookup".to_owned(),
        version: 1,
        schema: json!({"type":"object"}),
        schema_hash: ContentHash::sha256(b"lookup"),
    };

    let stream = adapter
        .stream(
            request(endpoint, vec![text_message(Role::User, "find")], vec![tool]),
            CancellationToken::new(),
        )
        .await
        .expect("HTTP response accepted");
    let events = stream.collect::<Vec<_>>().await;
    server.join().expect("fixture server joined");
    let error = events
        .into_iter()
        .find_map(Result::err)
        .expect("invalid index reports a protocol diagnostic");
    let ProviderError::ProtocolDiagnostic { diagnostic, .. } = &error else {
        panic!("expected a protocol diagnostic");
    };
    assert_eq!(
        diagnostic.anthropic_tool_use_start,
        Some(crate::AnthropicToolUseStartDiagnostic {
            index: crate::AnthropicToolIndexShape::Invalid,
            id: crate::AnthropicToolIdShape::Empty,
            name: crate::AnthropicToolNameMatch::Requested,
        })
    );
}

#[tokio::test]
async fn open_tool_block_stopped_by_max_tokens_is_a_typed_truncation() {
    let stream_body = [
        json!({"type":"message_start","message":{"usage":{"input_tokens":5}}}),
        json!({"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"toolu_truncated_open","name":"lookup","input":{}}}),
        json!({"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":"{\"query\":"}}),
        json!({"type":"message_delta","delta":{"stop_reason":"max_tokens"},"usage":{"output_tokens":128}}),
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
    let tool = ToolSchema {
        name: "lookup".to_owned(),
        version: 1,
        schema: json!({"type":"object"}),
        schema_hash: ContentHash::sha256(b"lookup"),
    };

    let stream = adapter
        .stream(
            request(endpoint, vec![text_message(Role::User, "find")], vec![tool]),
            CancellationToken::new(),
        )
        .await
        .expect("HTTP response accepted");
    let events = stream.collect::<Vec<_>>().await;
    server.join().expect("fixture server joined");
    assert!(matches!(events.last(), Some(Err(ProviderError::MaxTokens))));
    assert!(events.iter().any(|event| matches!(
        event,
        Ok(ProviderEvent::Usage(usage)) if usage.input == 5 && usage.output == 128
    )));
    assert!(!events.iter().any(|event| matches!(
        event,
        Ok(ProviderEvent::ToolCallComplete { .. } | ProviderEvent::Completed)
    )));
}

#[tokio::test]
async fn complete_tool_block_stopped_by_max_tokens_is_a_typed_truncation() {
    let stream_body = [
        json!({"type":"message_start","message":{"usage":{"input_tokens":5}}}),
        json!({"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"toolu_truncated_complete","name":"lookup","input":{}}}),
        json!({"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":"{\"query\":\"wake\"}"}}),
        json!({"type":"content_block_stop","index":0}),
        json!({"type":"message_delta","delta":{"stop_reason":"max_tokens"},"usage":{"output_tokens":128}}),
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
    let tool = ToolSchema {
        name: "lookup".to_owned(),
        version: 1,
        schema: json!({"type":"object"}),
        schema_hash: ContentHash::sha256(b"lookup"),
    };

    let stream = adapter
        .stream(
            request(endpoint, vec![text_message(Role::User, "find")], vec![tool]),
            CancellationToken::new(),
        )
        .await
        .expect("HTTP response accepted");
    let events = stream.collect::<Vec<_>>().await;
    server.join().expect("fixture server joined");
    assert!(matches!(events.last(), Some(Err(ProviderError::MaxTokens))));
    assert!(events.iter().any(|event| matches!(
        event,
        Ok(ProviderEvent::Usage(usage)) if usage.input == 5 && usage.output == 128
    )));
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, Ok(ProviderEvent::Completed)))
    );
}

#[tokio::test]
async fn max_tokens_stop_reason_emits_typed_truncation_after_usage() {
    let stream_body = [
        json!({"type":"message_start","message":{"usage":{"input_tokens":5}}}),
        json!({"type":"message_delta","delta":{"stop_reason":"max_tokens"},"usage":{"output_tokens":3}}),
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

    assert!(matches!(
        events.as_slice(),
        [Ok(ProviderEvent::Usage(usage)), Err(ProviderError::MaxTokens)]
            if usage.input == 5 && usage.output == 3
    ));
}

#[tokio::test]
async fn message_stop_completes_open_tool_with_empty_arguments() {
    let stream_body = [
        json!({"type":"message_start","message":{"usage":{"input_tokens":2}}}),
        json!({"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"toolu_empty","name":"lookup","input":{}}}),
        json!({"type":"message_delta","delta":{"stop_reason":"tool_use"},"usage":{"output_tokens":1}}),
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
    let tool = ToolSchema {
        name: "lookup".to_owned(),
        version: 1,
        schema: json!({"type":"object"}),
        schema_hash: ContentHash::sha256(b"lookup"),
    };

    let stream = adapter
        .stream(
            request(endpoint, vec![text_message(Role::User, "find")], vec![tool]),
            CancellationToken::new(),
        )
        .await
        .expect("HTTP response accepted");
    let events = stream.collect::<Vec<_>>().await;
    server.join().expect("fixture server joined");
    let events = events
        .into_iter()
        .collect::<Result<Vec<_>, _>>()
        .expect("message_stop completes an empty-input tool block");

    assert!(matches!(events.as_slice(), [
        ProviderEvent::ToolCallStarted { provider_call_id, name, .. },
        ProviderEvent::ToolCallComplete { provider_call_id: complete_id, name: complete_name, arguments, .. },
        ProviderEvent::Usage(usage),
        ProviderEvent::Completed,
    ] if provider_call_id.as_str() == "toolu_empty"
        && complete_id == provider_call_id
        && name == "lookup"
        && complete_name == "lookup"
        && arguments == &json!({})
        && usage.input == 2
        && usage.output == 1));
}

#[tokio::test]
async fn message_stop_completes_open_tool_with_accumulated_arguments() {
    let stream_body = [
        json!({"type":"message_start","message":{"usage":{"input_tokens":2}}}),
        json!({"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"toolu_args","name":"lookup","input":{}}}),
        json!({"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":"{\"query\":\"wake\"}"}}),
        json!({"type":"message_delta","delta":{"stop_reason":"tool_use"},"usage":{"output_tokens":1}}),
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
    let tool = ToolSchema {
        name: "lookup".to_owned(),
        version: 1,
        schema: json!({"type":"object"}),
        schema_hash: ContentHash::sha256(b"lookup"),
    };

    let stream = adapter
        .stream(
            request(endpoint, vec![text_message(Role::User, "find")], vec![tool]),
            CancellationToken::new(),
        )
        .await
        .expect("HTTP response accepted");
    let events = stream.collect::<Vec<_>>().await;
    server.join().expect("fixture server joined");
    let events = events
        .into_iter()
        .collect::<Result<Vec<_>, _>>()
        .expect("message_stop completes valid accumulated tool input");

    assert!(events.iter().any(|item| matches!(item,
        ProviderEvent::ToolCallComplete {
            provider_call_id,
            arguments,
            ..
        } if provider_call_id.as_str() == "toolu_args"
            && *arguments == json!({"query":"wake"})
    )));
    assert!(matches!(events.last(), Some(ProviderEvent::Completed)));
}

#[tokio::test]
async fn duplicate_message_stop_is_ignored_without_duplicate_terminal_events() {
    let stream_body = [
        json!({"type":"message_start","message":{"usage":{"input_tokens":1}}}),
        json!({"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":1}}),
        json!({"type":"message_stop"}),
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
                vec![text_message(Role::User, "hello")],
                Vec::new(),
            ),
            CancellationToken::new(),
        )
        .await
        .expect("HTTP response accepted");
    let events = stream.collect::<Vec<_>>().await;
    server.join().expect("fixture server joined");
    let events = events
        .into_iter()
        .collect::<Result<Vec<_>, _>>()
        .expect("duplicate message_stop is ignored");

    assert!(matches!(
        events.as_slice(),
        [ProviderEvent::Usage(_), ProviderEvent::Completed]
    ));
}

#[tokio::test]
async fn malformed_open_tool_input_at_message_stop_reports_bounded_context() {
    let untrusted_stop_reason = "private-provider-stop-reason";
    let mut stream_events = vec![
        json!({"type":"message_start","message":{"usage":{"input_tokens":2}}}),
        json!({"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"toolu_partial","name":"lookup","input":{}}}),
        json!({"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":"{"}}),
        json!({"type":"message_delta","delta":{"stop_reason":untrusted_stop_reason},"usage":{"output_tokens":1}}),
    ];
    stream_events.extend((0..8).map(|_| json!({"type":"ping"})));
    stream_events.push(json!({"type":"message_stop"}));
    let stream_body = stream_events
        .into_iter()
        .map(|data| event(&data))
        .collect::<String>();
    let (endpoint, _captured, server) = fixture("200 OK", stream_body, None);
    let adapter = AnthropicAdapter::new(
        ProviderId::from("anthropic"),
        endpoint.clone(),
        Arc::new(FixtureCredentials),
    );
    let tool = ToolSchema {
        name: "lookup".to_owned(),
        version: 1,
        schema: json!({"type":"object"}),
        schema_hash: ContentHash::sha256(b"lookup"),
    };

    let stream = adapter
        .stream(
            request(endpoint, vec![text_message(Role::User, "find")], vec![tool]),
            CancellationToken::new(),
        )
        .await
        .expect("HTTP response accepted");
    let events = stream.collect::<Vec<_>>().await;
    server.join().expect("fixture server joined");
    let error = events
        .into_iter()
        .find_map(Result::err)
        .expect("invalid partial input must remain a protocol failure");

    let ProviderError::ProtocolDiagnostic { diagnostic, .. } = &error else {
        panic!("expected a protocol diagnostic");
    };
    assert_eq!(diagnostic.event_type, "message_stop");
    assert_eq!(diagnostic.open_tool_blocks, 1);
    assert_eq!(diagnostic.stop_reason, Some("other"));
    assert!(diagnostic.stop_seen);
    assert_eq!(
        diagnostic.event_types.as_ref(),
        [
            "message_start",
            "content_block_start",
            "content_block_delta",
            "message_delta",
            "ping",
            "ping",
            "ping",
            "ping",
            "ping",
            "ping",
            "ping",
            "ping",
        ]
    );
    assert!(std::error::Error::source(&error).is_some());
    assert!(!error.to_string().contains(untrusted_stop_reason));
}

#[tokio::test]
async fn configured_anthropic_provider_id_is_used_for_route_validation() {
    let body = [
        json!({"type":"message_start","message":{"usage":{"input_tokens":1}}}),
        json!({"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":1}}),
        json!({"type":"message_stop"}),
    ]
    .into_iter()
    .map(|data| event(&data))
    .collect::<String>();
    let (endpoint, _captured, server) = fixture("200 OK", body, None);
    let provider_id = ProviderId::from("anthropic-custom");
    let adapter = AnthropicAdapter::new(
        provider_id.clone(),
        endpoint.clone(),
        Arc::new(FixtureCredentials),
    );
    let request = request_with_route(
        route_for_provider(endpoint, "anthropic-custom"),
        vec![text_message(Role::User, "hi")],
        Vec::new(),
    );

    let stream = adapter
        .stream(request, CancellationToken::new())
        .await
        .expect("configured provider id is accepted");
    let events = stream.collect::<Vec<_>>().await;
    server.join().expect("fixture server joined");
    assert!(matches!(events.last(), Some(Ok(ProviderEvent::Completed))));
}

#[tokio::test]
async fn anthropic_idle_read_timeout_maps_to_transient_error() {
    let start = event(&json!({"type":"message_start","message":{"usage":{"input_tokens":1}}}));
    let (endpoint, finish, server) = stalled_stream_fixture(&start);
    let adapter = AnthropicAdapter::new_with_idle_timeout(
        ProviderId::from("anthropic"),
        endpoint.clone(),
        Arc::new(FixtureCredentials),
        Some(Duration::from_millis(250)),
    );
    let stream = adapter
        .stream(
            request(endpoint, vec![text_message(Role::User, "hi")], Vec::new()),
            CancellationToken::new(),
        )
        .await
        .expect("fixture response accepted");
    let events = stream.collect::<Vec<_>>().await;
    finish.send(()).expect("release stalled fixture");
    server.join().expect("fixture server joined");

    assert!(
        matches!(events.as_slice(), [Err(error)] if error.failure_kind() == crate::FailureKind::Transient)
    );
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
async fn tool_call_without_native_provider_id_is_rejected_before_network_request() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind no-request fixture");
    listener
        .set_nonblocking(true)
        .expect("set no-request fixture nonblocking");
    let endpoint = format!("http://{}", listener.local_addr().expect("fixture address"));
    let call =
        ToolCall::new(ToolCallId::new(), "lookup", json!({"query":"hi"})).expect("valid tool call");
    let message = Message::new(
        MessageId::new(),
        Role::Assistant,
        vec![ContentBlock::ToolCall(call)],
    );
    let adapter = AnthropicAdapter::new(
        ProviderId::from("anthropic"),
        endpoint.clone(),
        Arc::new(FixtureCredentials),
    );

    let result = adapter
        .stream(
            request(endpoint, vec![message], Vec::new()),
            CancellationToken::new(),
        )
        .await;

    assert!(matches!(result, Err(ProviderError::InvalidRequest)));
    assert!(
        matches!(listener.accept(), Err(error) if error.kind() == std::io::ErrorKind::WouldBlock)
    );
}

#[tokio::test]
async fn anthropic_tool_wire_names_round_trip_without_aliasing() {
    let stream_body = [
        json!({"type":"message_start","message":{"usage":{"input_tokens":1}}}),
        json!({"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"toolu-dot","name":"hull_612e62","input":{}}}),
        json!({"type":"content_block_stop","index":0}),
        json!({"type":"message_delta","usage":{"output_tokens":1}}),
        json!({"type":"message_stop"}),
    ].into_iter().map(|data| event(&data)).collect::<String>();
    let (endpoint, captured, server) = fixture("200 OK", stream_body, None);
    let schema = |name: &str| ToolSchema {
        name: name.to_owned(),
        version: 1,
        schema: json!({"type":"object"}),
        schema_hash: ContentHash::sha256(name.as_bytes()),
    };
    let adapter = AnthropicAdapter::new(
        ProviderId::from("anthropic"),
        endpoint.clone(),
        Arc::new(FixtureCredentials),
    );

    let result = adapter
        .stream(
            request(
                endpoint,
                vec![text_message(Role::User, "validate names")],
                vec![schema("a.b"), schema("hull_612e62")],
            ),
            CancellationToken::new(),
        )
        .await;
    let events = result
        .expect("distinct names should stream")
        .collect::<Vec<_>>()
        .await
        .into_iter()
        .collect::<Result<Vec<_>, _>>()
        .expect("tool events decode");
    server.join().expect("fixture server joined");
    let request = captured.recv().expect("request captured");
    let request_body = request.split_once("\r\n\r\n").expect("HTTP body").1;
    let request_json: Value = serde_json::from_str(request_body).expect("request JSON");
    assert_eq!(request_json["tools"][0]["name"], "hull_612e62");
    assert_eq!(
        request_json["tools"][1]["name"],
        "hull_68756c6c5f363132653632"
    );
    assert!(events.iter().any(|item| matches!(item,
        ProviderEvent::ToolCallStarted { provider_call_id, name, .. }
            if provider_call_id.as_str() == "toolu-dot" && name == "a.b"
    )));
    assert!(events.iter().any(|item| matches!(item,
        ProviderEvent::ToolCallComplete { provider_call_id, name, .. }
            if provider_call_id.as_str() == "toolu-dot" && name == "a.b"
    )));
}

#[tokio::test]
async fn duplicate_anthropic_tool_wire_names_are_rejected_before_network_request() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind no-request fixture");
    listener
        .set_nonblocking(true)
        .expect("set no-request fixture nonblocking");
    let endpoint = format!("http://{}", listener.local_addr().expect("fixture address"));
    let schema = || ToolSchema {
        name: "lookup".to_owned(),
        version: 1,
        schema: json!({"type":"object"}),
        schema_hash: ContentHash::sha256(b"lookup"),
    };
    let adapter = AnthropicAdapter::new(
        ProviderId::from("anthropic"),
        endpoint.clone(),
        Arc::new(FixtureCredentials),
    );

    let result = adapter
        .stream(
            request(
                endpoint,
                vec![text_message(Role::User, "validate names")],
                vec![schema(), schema()],
            ),
            CancellationToken::new(),
        )
        .await;

    assert!(matches!(result, Err(ProviderError::InvalidRequest)));
    assert!(
        matches!(listener.accept(), Err(error) if error.kind() == std::io::ErrorKind::WouldBlock)
    );
}

#[tokio::test]
async fn orphan_tool_result_is_rejected_before_network_request() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind no-request fixture");
    listener
        .set_nonblocking(true)
        .expect("set no-request fixture nonblocking");
    let endpoint = format!("http://{}", listener.local_addr().expect("fixture address"));
    let result = ToolResult::new(
        ToolCallId::new(),
        Some(EffectId::new()),
        ToolOutcome::Success {
            content: vec![ContentBlock::Text {
                text: "done".to_owned(),
            }],
        },
    );
    let message = Message::new(
        MessageId::new(),
        Role::Tool,
        vec![ContentBlock::ToolResult(result)],
    );
    let adapter = AnthropicAdapter::new(
        ProviderId::from("anthropic"),
        endpoint.clone(),
        Arc::new(FixtureCredentials),
    );

    let result = adapter
        .stream(
            request(endpoint, vec![message], Vec::new()),
            CancellationToken::new(),
        )
        .await;

    assert!(matches!(result, Err(ProviderError::InvalidRequest)));
    assert!(
        matches!(listener.accept(), Err(error) if error.kind() == std::io::ErrorKind::WouldBlock)
    );
}

#[tokio::test]
async fn route_endpoint_mismatch_is_rejected_without_contacting_either_server() {
    let adapter_listener = TcpListener::bind("127.0.0.1:0").expect("bind adapter fixture");
    let route_listener = TcpListener::bind("127.0.0.1:0").expect("bind route fixture");
    let adapter_endpoint = format!(
        "http://{}",
        adapter_listener
            .local_addr()
            .expect("adapter fixture address")
    );
    let route_endpoint = format!(
        "http://{}",
        route_listener.local_addr().expect("route fixture address")
    );
    let (adapter_requests, adapter_server) = watch_for_request(adapter_listener);
    let (route_requests, route_server) = watch_for_request(route_listener);
    let adapter = AnthropicAdapter::new(
        ProviderId::from("anthropic"),
        adapter_endpoint,
        Arc::new(FixtureCredentials),
    );

    let result = adapter
        .stream(
            request_with_route(
                route(route_endpoint),
                vec![text_message(Role::User, "must not be sent")],
                Vec::new(),
            ),
            CancellationToken::new(),
        )
        .await;

    adapter_server.join().expect("adapter watcher joined");
    route_server.join().expect("route watcher joined");
    let adapter_request = adapter_requests.recv().expect("adapter observation");
    let route_request = route_requests.recv().expect("route observation");
    assert!(matches!(result, Err(ProviderError::InvalidRequest)));
    assert!(
        adapter_request.is_none(),
        "adapter endpoint received a request"
    );
    assert!(
        route_request.is_none(),
        "pinned route endpoint received a request"
    );
}

#[tokio::test]
async fn mismatched_route_provider_is_rejected_before_network_request() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind provider fixture");
    let endpoint = format!("http://{}", listener.local_addr().expect("fixture address"));
    let (requests, server) = watch_for_request(listener);
    let adapter = AnthropicAdapter::new(
        ProviderId::from("anthropic"),
        endpoint.clone(),
        Arc::new(FixtureCredentials),
    );

    let result = adapter
        .stream(
            request_with_route(
                route_for_provider(endpoint, "openai"),
                vec![text_message(Role::User, "must not be sent")],
                Vec::new(),
            ),
            CancellationToken::new(),
        )
        .await;

    server.join().expect("provider watcher joined");
    let request = requests.recv().expect("provider observation");
    assert!(matches!(result, Err(ProviderError::InvalidRequest)));
    assert!(request.is_none(), "mismatched provider received a request");
}

#[tokio::test]
async fn duplicate_internal_tool_call_ids_are_rejected_before_network_request() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind duplicate-call fixture");
    let endpoint = format!("http://{}", listener.local_addr().expect("fixture address"));
    let (requests, server) = watch_for_request(listener);
    let call_id = ToolCallId::new();
    let first = ToolCall::new(call_id, "first", json!({"value": 1}))
        .expect("valid first tool call")
        .with_provider_call_id(ProviderCallId::new("toolu_first").expect("native ID"));
    let second = ToolCall::new(call_id, "second", json!({"value": 2}))
        .expect("valid second tool call")
        .with_provider_call_id(ProviderCallId::new("toolu_second").expect("native ID"));
    let message = Message::new(
        MessageId::new(),
        Role::Assistant,
        vec![
            ContentBlock::ToolCall(first),
            ContentBlock::ToolCall(second),
        ],
    );
    let adapter = AnthropicAdapter::new(
        ProviderId::from("anthropic"),
        endpoint.clone(),
        Arc::new(FixtureCredentials),
    );

    let result = adapter
        .stream(
            request(endpoint, vec![message], Vec::new()),
            CancellationToken::new(),
        )
        .await;

    server.join().expect("duplicate-call watcher joined");
    let request = requests.recv().expect("duplicate-call observation");
    assert!(matches!(result, Err(ProviderError::InvalidRequest)));
    assert!(request.is_none(), "duplicate internal IDs reached HTTP");
}

#[tokio::test]
async fn status_errors_are_mapped_without_exposing_response_body_or_key() {
    for (status_line, status_code, wire_error_type, retry_after, expected) in [
        (
            "401 Unauthorized",
            401,
            "authentication_error",
            None,
            ProviderError::Authentication,
        ),
        (
            "402 Payment Required",
            402,
            "billing_error",
            None,
            ProviderError::Protocol,
        ),
        (
            "429 Too Many Requests",
            429,
            "rate_limit_error",
            Some("12"),
            ProviderError::RateLimited {
                retry_after: Some(Duration::from_secs(12)),
            },
        ),
        (
            "400 Bad Request",
            400,
            "invalid_request_error",
            None,
            ProviderError::InvalidRequest,
        ),
        (
            "503 Service Unavailable",
            503,
            "api_error",
            None,
            ProviderError::Transient,
        ),
        (
            "409 Conflict",
            409,
            "conflict_error",
            None,
            ProviderError::Transient,
        ),
        (
            "504 Gateway Timeout",
            504,
            "timeout_error",
            None,
            ProviderError::Transient,
        ),
    ] {
        let body = serde_json::json!({
            "type": "error",
            "error": { "type": wire_error_type, "message": "sensitive provider response" }
        })
        .to_string();
        let (endpoint, captured, server) = fixture(status_line, body, retry_after);
        let adapter = AnthropicAdapter::new(
            ProviderId::from("anthropic"),
            endpoint.clone(),
            Arc::new(FixtureCredentials),
        );
        let result = adapter
            .stream(
                request(endpoint, vec![text_message(Role::User, "hi")], Vec::new()),
                CancellationToken::new(),
            )
            .await;
        let Err(error) = result else {
            panic!("expected provider error");
        };
        server.join().expect("fixture server joined");
        let captured = captured.recv().expect("captured request");
        assert!(captured.contains("test-key"));
        let ProviderError::HttpResponse {
            status: response_status,
            error_type,
            source,
        } = &error
        else {
            panic!("expected HTTP diagnostic metadata");
        };
        assert_eq!(*response_status, status_code);
        assert_eq!(*error_type, wire_error_type);
        let expected_failure_kind = expected.failure_kind();
        assert_eq!(**source, expected);
        assert_eq!(error.failure_kind(), expected_failure_kind);
        let rendered = format!("{error:?} {error}");
        assert!(!rendered.contains("test-key"));
        assert!(!rendered.contains("sensitive provider response"));
    }
}

#[tokio::test]
async fn large_error_body_is_not_read_to_completion() {
    let (endpoint, shutdown, server) = partial_error_body_fixture();
    let adapter = AnthropicAdapter::new(
        ProviderId::from("anthropic"),
        endpoint.clone(),
        Arc::new(FixtureCredentials),
    );

    let result = tokio::time::timeout(
        Duration::from_secs(2),
        adapter.stream(
            request(endpoint, vec![text_message(Role::User, "hi")], Vec::new()),
            CancellationToken::new(),
        ),
    )
    .await;
    let _ = shutdown.send(());
    server.join().expect("partial error fixture joined");
    let result = result.expect("error mapping must not wait for the complete provider body");
    assert!(matches!(
        result,
        Err(ProviderError::HttpResponse {
            source,
            ..
        }) if *source == ProviderError::InvalidRequest
    ));
}

#[tokio::test]
async fn openai_http_auth_rejection_preserves_status_without_exposing_response_body() {
    let body = serde_json::json!({
        "error": { "message": "private provider response" }
    })
    .to_string();
    let (endpoint, captured, server) = fixture("401 Unauthorized", body, None);
    let adapter = OpenAiAdapter::new(
        ProviderId::from("openai"),
        endpoint.clone(),
        Arc::new(FixtureCredentials),
    );
    let result = adapter
        .stream(
            request_with_route(
                route_for_provider(endpoint, "openai"),
                vec![text_message(Role::User, "hi")],
                Vec::new(),
            ),
            CancellationToken::new(),
        )
        .await;

    server.join().expect("fixture server joined");
    let captured = captured.recv().expect("captured request");
    assert!(captured.contains("test-key"));
    let Err(error) = result else {
        panic!("expected provider error");
    };
    assert!(matches!(
        &error,
        ProviderError::HttpResponse {
            status: 401,
            error_type: "authentication_error",
            source,
        } if **source == ProviderError::Authentication
    ));
    assert_eq!(error.failure_kind(), crate::FailureKind::Authentication);
    let rendered = format!("{error:?} {error}");
    assert!(!rendered.contains("test-key"));
    assert!(!rendered.contains("private provider response"));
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
