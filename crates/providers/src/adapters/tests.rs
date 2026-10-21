use super::{AnthropicAdapter, AuthError, CredentialSource, Secret};
use crate::{
    Capability, CapabilityAvailability, CapabilityRequirements, DisclosureApprovals,
    DisclosureCategory, Provider, ProviderError, ProviderEvent, ProviderRequest, Route,
    RouteCapabilities, RouteId,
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
    sync::{Arc, mpsc},
    thread,
    time::Duration,
};
use tokio_util::sync::CancellationToken;

struct FixtureCredentials;

impl CredentialSource for FixtureCredentials {
    fn resolve(&self, _reference: &crate::CredentialRef) -> Result<Secret, AuthError> {
        Ok(Secret::new("test-key"))
    }
}

fn route(endpoint: String) -> Route {
    Route::new(
        RouteId::from("anthropic-test"),
        crate::ProviderId::from("anthropic"),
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
        [DisclosureCategory::Project]
            .into_iter()
            .collect::<DisclosureApprovals>(),
    )
}

fn request(endpoint: String, messages: Vec<Message>, tools: Vec<ToolSchema>) -> ProviderRequest {
    ProviderRequest::new(
        RunId::new(),
        AttemptId::new(),
        route(endpoint),
        messages,
        tools,
        Some(128),
    )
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
        json!({"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":3}}),
        json!({"type":"message_stop"}),
    ]
    .into_iter()
    .map(|data| event(&data))
    .collect::<String>();
    let (endpoint, captured, server) = fixture("200 OK", stream_body, None);
    let adapter = AnthropicAdapter::new(endpoint.clone(), Arc::new(FixtureCredentials));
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
            if usage.input == 5 && usage.output == 3 && usage.cache_read == 2 && usage.cache_write == 1
    )));
    assert!(matches!(events.last(), Some(ProviderEvent::Completed)));
}

#[tokio::test]
async fn status_errors_are_mapped_without_exposing_response_body_or_key() {
    for (status, retry_after, expected) in [
        ("401 Unauthorized", None, ProviderError::Authentication),
        (
            "429 Too Many Requests",
            Some("12"),
            ProviderError::RateLimited {
                retry_after: Some(Duration::from_secs(12)),
            },
        ),
        ("400 Bad Request", None, ProviderError::InvalidRequest),
        ("503 Service Unavailable", None, ProviderError::Transient),
    ] {
        let (endpoint, captured, server) = fixture(
            status,
            "sensitive provider response".to_owned(),
            retry_after,
        );
        let adapter = AnthropicAdapter::new(endpoint.clone(), Arc::new(FixtureCredentials));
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
        assert_eq!(error, expected);
        let rendered = format!("{error:?} {error}");
        assert!(!rendered.contains("test-key"));
        assert!(!rendered.contains("sensitive provider response"));
    }
}

#[tokio::test]
async fn malformed_or_truncated_stream_fails_as_protocol_error() {
    let (endpoint, _captured, server) = fixture(
        "200 OK",
        "data: {\"type\":\"message_start\",\"message\":{\"usage\":{\"input_tokens\":1}}}\n"
            .to_owned(),
        None,
    );
    let adapter = AnthropicAdapter::new(endpoint.clone(), Arc::new(FixtureCredentials));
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
        EffectId::new(),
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
    let adapter = AnthropicAdapter::new("http://127.0.0.1:1", Arc::new(FixtureCredentials));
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
            Err(AuthError)
        }
    }
    let adapter = AnthropicAdapter::new("http://127.0.0.1:1", Arc::new(Missing));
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
    assert!(AuthError.to_string().contains("key_REDACTED"));
}
