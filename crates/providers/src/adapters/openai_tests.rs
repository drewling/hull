use crate::{
    Capability, Provider, ProviderEffort, ProviderError, ProviderEvent, ProviderId,
    ProviderRequest, Route, RouteCapabilities, RouteId,
    adapters::{AuthError, CredentialSource, OpenAiAdapter, Secret},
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
        Ok(Secret::new("fixture-key"))
    }
}

fn route(endpoint: String, provider: &str) -> Route {
    Route::new(
        RouteId::from("fixture-route"),
        ProviderId::from(provider),
        endpoint,
        "gpt-test",
        Some(crate::CredentialRef::from("fixture")),
        RouteCapabilities {
            required: [Capability::Streaming].into_iter().collect(),
            available: [Capability::Streaming, Capability::ToolCalls]
                .into_iter()
                .collect(),
        },
    )
}

fn request(endpoint: String, provider: &str, messages: Vec<Message>) -> ProviderRequest {
    ProviderRequest::new(
        RunId::new(),
        AttemptId::new(),
        route(endpoint, provider),
        messages,
        Vec::new(),
        Some(128),
    )
}

#[test]
fn responses_request_maps_effort_and_output_cap() {
    let request = request(
        "https://api.openai.com/v1".into(),
        "openai",
        vec![text(Role::User, "hi")],
    )
    .with_effort(Some(ProviderEffort::Low));

    let body = super::request_body(&request, false).expect("valid OpenAI request");

    assert_eq!(body["reasoning"]["effort"], "low");
    assert_eq!(body["max_output_tokens"], 128);
}

#[test]
fn openai_session_expiry_recommends_keychain_only_for_explicit_access_denial() {
    assert_eq!(
        super::map_openai_session_expiry_error(super::OpenAiSiwcError::KeychainDenied).to_string(),
        "provider credential is unavailable; unlock Keychain or approve Hull access, then retry"
    );
    assert_eq!(
        super::map_openai_session_expiry_error(super::OpenAiSiwcError::Other).to_string(),
        "provider credential state is unavailable"
    );
}

#[test]
fn only_explicit_context_length_code_maps_to_context_window_error() {
    let nested_code = json!({
        "response": {
            "error": { "code": "context_length_exceeded" }
        }
    });
    assert_eq!(
        super::map_api_error(&nested_code),
        ProviderError::ContextWindowExceeded
    );

    let top_level_code = json!({
        "error": { "code": "context_length_exceeded" }
    });
    assert_eq!(
        super::map_api_error(&top_level_code),
        ProviderError::ContextWindowExceeded
    );

    let generic_invalid_request = json!({
        "response": {
            "error": {
                "code": "invalid_request_error",
                "message": "context length exceeded"
            }
        }
    });
    assert_eq!(
        super::map_api_error(&generic_invalid_request),
        ProviderError::InvalidRequest
    );

    let status_without_code = json!({
        "response": {
            "status": 413,
            "error": { "message": "context length exceeded" }
        }
    });
    assert_eq!(
        super::map_api_error(&status_without_code),
        ProviderError::Protocol
    );
}

#[test]
fn unknown_response_code_uses_only_an_allowlisted_nested_error_type() {
    let event = json!({
        "type": "response.failed",
        "response": { "error": {
            "code": "secret-shaped-unrecognized-code",
            "type": "invalid_request_error",
            "message": "private provider body text"
        }}
    });

    let error = super::map_api_error(&event);

    assert_eq!(error, ProviderError::InvalidRequest);
    assert!(
        !error
            .to_string()
            .contains("secret-shaped-unrecognized-code")
    );
    assert!(!error.to_string().contains("private provider body text"));
}

#[tokio::test]
async fn flat_response_error_event_preserves_safe_rate_limit_reason() {
    let body = sse(&json!({
        "type": "error",
        "code": "rate_limit_exceeded",
        "message": "private provider body text"
    }));
    let (endpoint, _received, server) = fixture("200 OK", "", &body);
    let adapter = OpenAiAdapter::new(
        ProviderId::from("openai"),
        endpoint.clone(),
        Arc::new(FixtureCredentials),
    );
    let events = adapter
        .stream(
            request(endpoint, "openai", vec![text(Role::User, "hi")]),
            CancellationToken::new(),
        )
        .await
        .expect("stream opens")
        .collect::<Vec<_>>()
        .await;
    server.join().expect("fixture joins");

    let error = events
        .iter()
        .find_map(|event| event.as_ref().err())
        .expect("flat API error event must fail the stream");
    assert_eq!(error, &ProviderError::RateLimited { retry_after: None });
    assert!(!error.to_string().contains("private provider body text"));
}

#[test]
fn flat_transient_error_codes_map_without_exposing_messages() {
    for code in ["server_error", "service_unavailable"] {
        let event = json!({
            "type": "error",
            "code": code,
            "message": "private provider body text"
        });

        let error = super::map_api_error(&event);

        assert_eq!(error, ProviderError::Transient, "code: {code}");
        assert_eq!(super::safe_api_error_code(&event), code);
        assert!(!error.to_string().contains(code));
        assert!(!error.to_string().contains("private provider body text"));
    }
}

#[test]
fn openai_response_integer_overflow_retains_source_without_changing_safe_diagnostic() {
    assert_eq!(
        super::parse_input_token_count(&json!({"input_tokens": 17})),
        Ok(17)
    );
    assert_eq!(super::output_index(&json!({"output_index": 17})), Ok(17));

    let overflow = u64::from(u32::MAX) + 1;
    let assert_redacted_overflow = |error: ProviderError| {
        assert_eq!(error, ProviderError::Protocol);
        assert_eq!(error.to_string(), "provider returned an invalid response");
        assert!(!format!("{error:?}").contains(&overflow.to_string()));

        let redacted_source = std::error::Error::source(&error).expect("retained cause wrapper");
        assert_eq!(
            redacted_source.to_string(),
            "provider error source ([REDACTED])"
        );
        assert!(
            std::error::Error::source(redacted_source)
                .expect("typed integer conversion cause")
                .is::<std::num::TryFromIntError>()
        );
    };
    assert_redacted_overflow(
        super::parse_input_token_count(&json!({"input_tokens": overflow}))
            .expect_err("oversized provider count must be rejected"),
    );
    assert_redacted_overflow(
        super::output_index(&json!({"output_index": overflow}))
            .expect_err("oversized output index must be rejected"),
    );
}

fn text(role: Role, value: &str) -> Message {
    Message::new(
        MessageId::new(),
        role,
        vec![ContentBlock::Text {
            text: value.to_owned(),
        }],
    )
}

fn fixture(
    status: &str,
    headers: &str,
    body: &str,
) -> (String, mpsc::Receiver<String>, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind fixture");
    let endpoint = format!("http://{}", listener.local_addr().expect("fixture address"));
    let status = status.to_owned();
    let headers = headers.to_owned();
    let body = body.to_owned();
    let (send, receive) = mpsc::channel();
    let thread = thread::spawn(move || {
        let (mut socket, _) = listener.accept().expect("accept request");
        let request = read_request(&mut socket);
        send.send(String::from_utf8_lossy(&request).into_owned())
            .expect("send captured request");
        write!(socket, "HTTP/1.1 {status}\r\n{headers}content-type: text/event-stream\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len()).expect("write response");
        socket.flush().expect("flush response");
    });
    (endpoint, receive, thread)
}

fn stalled_stream_fixture(data: &str) -> (String, mpsc::Sender<()>, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind stalled fixture");
    let endpoint = format!("http://{}", listener.local_addr().expect("fixture address"));
    let data = data.to_owned();
    let (finish, wait_for_finish) = mpsc::channel();
    let server = thread::spawn(move || {
        let (mut socket, _) = listener.accept().expect("accept request");
        let _request = read_request(&mut socket);
        write!(socket, "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ntransfer-encoding: chunked\r\nconnection: keep-alive\r\n\r\n{:X}\r\n{data}\r\n", data.len()).expect("write SSE chunk");
        socket.flush().expect("flush SSE chunk");
        wait_for_finish
            .recv_timeout(Duration::from_secs(5))
            .expect("wait for timeout assertion");
    });
    (endpoint, finish, server)
}

fn read_request(socket: &mut TcpStream) -> Vec<u8> {
    socket
        .set_read_timeout(Some(Duration::from_secs(3)))
        .expect("set read timeout");
    let mut bytes = Vec::new();
    let mut chunk = [0_u8; 4096];
    loop {
        let count = socket.read(&mut chunk).expect("read request");
        assert_ne!(count, 0, "request closed before complete");
        bytes.extend_from_slice(&chunk[..count]);
        if let Some(end) = bytes.windows(4).position(|window| window == b"\r\n\r\n") {
            let header = String::from_utf8_lossy(&bytes[..end]);
            let length = header
                .lines()
                .find_map(|line| {
                    let (name, value) = line.split_once(':')?;
                    name.eq_ignore_ascii_case("content-length")
                        .then(|| value.trim().parse::<usize>().ok())
                        .flatten()
                })
                .unwrap_or(0);
            if bytes.len() >= end + 4 + length {
                return bytes;
            }
        }
    }
}

fn no_request(listener: &TcpListener) {
    listener.set_nonblocking(true).expect("set nonblocking");
    assert!(
        matches!(listener.accept(), Err(error) if error.kind() == std::io::ErrorKind::WouldBlock)
    );
}

fn sse(event: &Value) -> String {
    format!("data: {event}\n\n")
}

fn captured_body(request: &str) -> Value {
    let (_, body) = request.split_once("\r\n\r\n").expect("request body");
    serde_json::from_str(body).expect("JSON request body")
}

#[test]
fn siwc_responses_request_uses_instructions_without_system_input_or_output_cap() {
    let provider_request = ProviderRequest::new(
        RunId::new(),
        AttemptId::new(),
        route("https://api.openai.com/v1".to_owned(), "openai"),
        vec![
            text(Role::System, "Hull-specific instruction"),
            text(Role::User, "hello"),
        ],
        Vec::new(),
        Some(128),
    )
    .with_effort(Some(ProviderEffort::Low));

    let body = super::request_body(&provider_request, true).expect("valid SIWC request");

    assert_eq!(body["instructions"], "Hull-specific instruction");
    assert_eq!(body["stream"], true);
    assert_eq!(body["reasoning"]["effort"], "low");
    assert!(body.get("max_output_tokens").is_none());
    let input = body["input"].as_array().expect("Responses input");
    assert_eq!(input.len(), 1);
    assert_eq!(input[0]["role"], "user");
    assert_eq!(input[0]["content"], "hello");
}

#[tokio::test]
async fn streams_text_usage_and_bearer_auth_from_local_fixture() {
    let body = format!(
        "{}{}",
        sse(&json!({"type":"response.output_text.delta","delta":"hello"})),
        sse(&json!({
            "type":"response.completed",
            "response":{"usage":{
                "input_tokens":7,
                "output_tokens":3,
                "input_tokens_details":{
                    "cached_tokens":2,
                    "cache_write_tokens":1,
                    "cache_write_tokens_details":{"ttl_30m_tokens":1,"ttl_12h_tokens":0}
                }
            }}
        }))
    );
    let (endpoint, received, server) = fixture("200 OK", "", &body);
    let adapter = OpenAiAdapter::new(
        ProviderId::from("openai"),
        endpoint.clone(),
        Arc::new(FixtureCredentials),
    );
    let stream = adapter
        .stream(
            request(endpoint, "openai", vec![text(Role::User, "hi")]),
            CancellationToken::new(),
        )
        .await
        .expect("stream opens");
    let events = stream.collect::<Vec<_>>().await;
    server.join().expect("fixture joins");
    assert!(matches!(events[0], Ok(ProviderEvent::TextDelta(ref text)) if text == "hello"));
    assert!(matches!(events[1], Ok(ProviderEvent::Usage(ref usage))
    if usage.input == 7
        && usage.output == 3
        && usage.cache_read == Some(2)
        && usage.cache_write == Some(1)
        && usage.cache_write_details.as_ref().is_some_and(|details|
            matches!(details, hull_core::CacheWriteDetails::OpenAi {
                cache_write_30m: Some(1), cache_write_12h: Some(0)
            }))));
    assert!(matches!(events[2], Ok(ProviderEvent::Completed)));
    let request = received.recv().expect("request captured");
    assert!(
        request
            .to_ascii_lowercase()
            .contains("authorization: bearer fixture-key")
    );
    assert!(request.contains("POST /v1/responses HTTP/1.1"));
}

#[tokio::test]
async fn idle_read_timeout_maps_to_transient_error() {
    let (endpoint, finish, server) = stalled_stream_fixture(&sse(
        &json!({"type":"response.output_text.delta","delta":"before stall"}),
    ));
    let adapter = OpenAiAdapter::new_with_idle_timeout(
        ProviderId::from("openai"),
        endpoint.clone(),
        Arc::new(FixtureCredentials),
        Some(Duration::from_millis(50)),
    );
    let mut stream = adapter
        .stream(
            request(endpoint, "openai", vec![text(Role::User, "hi")]),
            CancellationToken::new(),
        )
        .await
        .expect("fixture response accepted");
    let first_event = stream.next().await;
    let timeout_event = stream.next().await;
    finish.send(()).expect("release stalled fixture");
    server.join().expect("stalled fixture joins");

    assert!(matches!(
        first_event,
        Some(Ok(ProviderEvent::TextDelta(ref text))) if text == "before stall"
    ));
    assert!(
        matches!(timeout_event, Some(Err(error)) if error.failure_kind() == crate::FailureKind::Transient)
    );
}

#[tokio::test]
async fn disabled_idle_timeout_still_obeys_explicit_cancellation() {
    let (endpoint, finish, server) = stalled_stream_fixture(&sse(
        &json!({"type":"response.output_text.delta","delta":"before stall"}),
    ));
    let adapter = OpenAiAdapter::new_with_idle_timeout(
        ProviderId::from("openai"),
        endpoint.clone(),
        Arc::new(FixtureCredentials),
        None,
    );
    let cancellation = CancellationToken::new();
    let mut stream = Box::pin(
        adapter
            .stream(
                request(endpoint, "openai", vec![text(Role::User, "hi")]),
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
async fn route_provider_and_endpoint_mismatch_are_rejected_before_network() {
    let wrong_provider = TcpListener::bind("127.0.0.1:0").expect("bind provider listener");
    let endpoint = format!("http://{}", wrong_provider.local_addr().expect("address"));
    let adapter = OpenAiAdapter::new(
        ProviderId::from("openai"),
        endpoint.clone(),
        Arc::new(FixtureCredentials),
    );
    let result = adapter
        .stream(
            request(
                endpoint.clone(),
                "not-openai",
                vec![text(Role::User, "secret")],
            ),
            CancellationToken::new(),
        )
        .await;
    assert!(matches!(result, Err(ProviderError::InvalidRequest)));
    no_request(&wrong_provider);

    let pinned = TcpListener::bind("127.0.0.1:0").expect("bind pinned listener");
    let adapter_target = TcpListener::bind("127.0.0.1:0").expect("bind adapter listener");
    let pinned_url = format!("http://{}", pinned.local_addr().expect("pinned address"));
    let adapter_url = format!(
        "http://{}",
        adapter_target.local_addr().expect("adapter address")
    );
    let adapter = OpenAiAdapter::new(
        ProviderId::from("openai"),
        adapter_url,
        Arc::new(FixtureCredentials),
    );
    let result = adapter
        .stream(
            request(pinned_url, "openai", vec![text(Role::User, "secret")]),
            CancellationToken::new(),
        )
        .await;
    assert!(matches!(result, Err(ProviderError::InvalidRequest)));
    no_request(&pinned);
    no_request(&adapter_target);
}

#[tokio::test]
async fn missing_native_id_or_orphan_tool_result_is_rejected_before_network() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind listener");
    let endpoint = format!("http://{}", listener.local_addr().expect("address"));
    let call = ToolCall::new(ToolCallId::new(), "lookup", json!({})).expect("valid call");
    let provider_request = request(
        endpoint.clone(),
        "openai",
        vec![Message::new(
            MessageId::new(),
            Role::Assistant,
            vec![ContentBlock::ToolCall(call)],
        )],
    );
    let adapter = OpenAiAdapter::new(
        ProviderId::from("openai"),
        endpoint.clone(),
        Arc::new(FixtureCredentials),
    );
    assert!(matches!(
        adapter
            .stream(provider_request, CancellationToken::new())
            .await,
        Err(ProviderError::InvalidRequest)
    ));
    no_request(&listener);

    let listener = TcpListener::bind("127.0.0.1:0").expect("bind listener");
    let endpoint = format!("http://{}", listener.local_addr().expect("address"));
    let result = ToolResult::new(
        ToolCallId::new(),
        Some(EffectId::new()),
        ToolOutcome::Success { content: vec![] },
    );
    let provider_request = request(
        endpoint.clone(),
        "openai",
        vec![Message::new(
            MessageId::new(),
            Role::Tool,
            vec![ContentBlock::ToolResult(result)],
        )],
    );
    let adapter = OpenAiAdapter::new(
        ProviderId::from("openai"),
        endpoint,
        Arc::new(FixtureCredentials),
    );
    assert!(matches!(
        adapter
            .stream(provider_request, CancellationToken::new())
            .await,
        Err(ProviderError::InvalidRequest)
    ));
    no_request(&listener);
}

#[test]
fn tool_result_reuses_the_native_provider_call_id() {
    let internal_id = ToolCallId::new();
    let native_id = ProviderCallId::new("call_native_123").expect("valid provider call ID");
    let call = ToolCall::new(internal_id, "lookup", json!({"query":"x"}))
        .expect("valid tool call")
        .with_provider_call_id(native_id);
    let result = ToolResult::new(
        internal_id,
        Some(EffectId::new()),
        ToolOutcome::Success {
            content: vec![ContentBlock::Text {
                text: "found".to_owned(),
            }],
        },
    );
    let provider_request = request(
        "http://127.0.0.1:1".to_owned(),
        "openai",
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
    );

    let body = super::request_body(&provider_request, false).expect("valid call/result pair");
    assert_eq!(body["input"][0]["call_id"], "call_native_123");
    assert_eq!(body["input"][1]["call_id"], "call_native_123");
}

#[tokio::test]
async fn duplicate_native_tool_ids_are_rejected_before_network() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind listener");
    let endpoint = format!("http://{}", listener.local_addr().expect("address"));
    let native_id = ProviderCallId::new("same-call").expect("valid id");
    let calls = ["first", "second"].map(|name| {
        ToolCall::new(ToolCallId::new(), name, json!({}))
            .expect("valid call")
            .with_provider_call_id(native_id.clone())
    });
    let message = Message::new(
        MessageId::new(),
        Role::Assistant,
        calls.into_iter().map(ContentBlock::ToolCall).collect(),
    );
    let adapter = OpenAiAdapter::new(
        ProviderId::from("openai"),
        endpoint.clone(),
        Arc::new(FixtureCredentials),
    );
    assert!(matches!(
        adapter
            .stream(
                request(endpoint, "openai", vec![message]),
                CancellationToken::new()
            )
            .await,
        Err(ProviderError::InvalidRequest)
    ));
    no_request(&listener);
}

#[tokio::test]
async fn openai_tool_wire_names_round_trip_without_aliasing() {
    let body = [
        json!({"type":"response.output_item.added","output_index":0,"item":{"type":"function_call","call_id":"call-dot","name":"hull_612e62"}}),
        json!({"type":"response.output_item.done","output_index":0,"item":{"type":"function_call","call_id":"call-dot","name":"hull_612e62","arguments":"{}"}}),
        json!({"type":"response.completed","response":{"usage":{"input_tokens":1,"output_tokens":1}}}),
    ].into_iter().map(|event| sse(&event)).collect::<String>();
    let (endpoint, received, server) = fixture("200 OK", "", &body);
    let schema = |name: &str| ToolSchema {
        name: name.to_owned(),
        version: 1,
        schema: json!({"type":"object"}),
        schema_hash: ContentHash::sha256(name.as_bytes()),
    };
    let adapter = OpenAiAdapter::new(
        ProviderId::from("openai"),
        endpoint.clone(),
        Arc::new(FixtureCredentials),
    );
    let request = ProviderRequest::new(
        RunId::new(),
        AttemptId::new(),
        route(endpoint, "openai"),
        vec![text(Role::User, "validate names")],
        vec![schema("a.b"), schema("hull_612e62")],
        Some(128),
    );

    let events = adapter
        .stream(request, CancellationToken::new())
        .await
        .expect("distinct names should stream")
        .collect::<Vec<_>>()
        .await;
    server.join().expect("fixture joins");
    let request = received.recv().expect("request captured");
    let sent_tools = &captured_body(&request)["tools"];
    assert_eq!(sent_tools[0]["name"], "hull_612e62");
    assert_eq!(sent_tools[1]["name"], "hull_68756c6c5f363132653632");
    assert!(events.iter().any(|event| matches!(event,
        Ok(ProviderEvent::ToolCallComplete { name, provider_call_id, .. })
            if name == "a.b" && provider_call_id.as_str() == "call-dot"
    )));
}

#[tokio::test]
async fn duplicate_openai_tool_wire_names_are_rejected_before_network() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind listener");
    listener
        .set_nonblocking(true)
        .expect("set listener nonblocking");
    let endpoint = format!("http://{}", listener.local_addr().expect("address"));
    let schema = || ToolSchema {
        name: "lookup".to_owned(),
        version: 1,
        schema: json!({"type":"object"}),
        schema_hash: ContentHash::sha256(b"lookup"),
    };
    let adapter = OpenAiAdapter::new(
        ProviderId::from("openai"),
        endpoint.clone(),
        Arc::new(FixtureCredentials),
    );
    let request = ProviderRequest::new(
        RunId::new(),
        AttemptId::new(),
        route(endpoint, "openai"),
        vec![text(Role::User, "validate names")],
        vec![schema(), schema()],
        Some(128),
    );

    assert!(matches!(
        adapter.stream(request, CancellationToken::new()).await,
        Err(ProviderError::InvalidRequest)
    ));
    no_request(&listener);
}

#[tokio::test]
async fn empty_tool_arguments_complete_as_empty_object() {
    let body = [
        json!({"type":"response.output_item.added","output_index":0,"item":{"type":"function_call","call_id":"call-1","name":"lookup"}}),
        json!({"type":"response.output_item.done","output_index":0,"item":{"type":"function_call","call_id":"call-1","name":"lookup","arguments":""}}),
        json!({"type":"response.completed","response":{"usage":{"input_tokens":1,"output_tokens":1}}}),
    ].into_iter().map(|event| sse(&event)).collect::<String>();
    let (endpoint, _received, server) = fixture("200 OK", "", &body);
    let adapter = OpenAiAdapter::new(
        ProviderId::from("openai"),
        endpoint.clone(),
        Arc::new(FixtureCredentials),
    );
    let stream = adapter
        .stream(
            ProviderRequest::new(
                RunId::new(),
                AttemptId::new(),
                route(endpoint, "openai"),
                vec![text(Role::User, "call")],
                vec![ToolSchema {
                    name: "lookup".to_owned(),
                    version: 1,
                    schema: json!({"type":"object"}),
                    schema_hash: ContentHash::sha256(b"lookup"),
                }],
                Some(128),
            ),
            CancellationToken::new(),
        )
        .await
        .expect("stream opens");
    let events = stream.collect::<Vec<_>>().await;
    server.join().expect("fixture joins");
    assert!(events.iter().any(|event| matches!(event, Ok(ProviderEvent::ToolCallComplete { provider_call_id, arguments, .. }) if provider_call_id.as_str() == "call-1" && arguments == &json!({}))));
}

#[tokio::test]
async fn duplicate_response_call_ids_report_bounded_protocol_context() {
    let body = [
        json!({"type":"response.output_item.added","output_index":0,"item":{"type":"function_call","call_id":"duplicate","name":"one"}}),
        json!({"type":"response.output_item.added","output_index":1,"item":{"type":"function_call","call_id":"duplicate","name":"two"}}),
    ].into_iter().map(|event| sse(&event)).collect::<String>();
    let (endpoint, _received, server) = fixture("200 OK", "", &body);
    let schema = |name: &str| ToolSchema {
        name: name.to_owned(),
        version: 1,
        schema: json!({"type":"object"}),
        schema_hash: ContentHash::sha256(name.as_bytes()),
    };
    let adapter = OpenAiAdapter::new(
        ProviderId::from("openai"),
        endpoint.clone(),
        Arc::new(FixtureCredentials),
    );
    let stream = adapter
        .stream(
            ProviderRequest::new(
                RunId::new(),
                AttemptId::new(),
                route(endpoint, "openai"),
                vec![text(Role::User, "hi")],
                vec![schema("one"), schema("two")],
                Some(128),
            ),
            CancellationToken::new(),
        )
        .await
        .expect("stream opens");
    let events = stream.collect::<Vec<_>>().await;
    server.join().expect("fixture joins");
    let error = events
        .iter()
        .find_map(|event| event.as_ref().err())
        .expect("duplicate call id must fail the stream");
    let ProviderError::ProtocolDiagnostic { diagnostic, .. } = error else {
        panic!("stream protocol failure should include bounded context");
    };
    assert_eq!(diagnostic.http_status, Some(200));
    assert_eq!(diagnostic.event_type, "response.output_item.added");
    assert_eq!(diagnostic.open_tool_blocks, 1);
    assert_eq!(
        diagnostic.event_types.as_ref(),
        &["response.output_item.added", "response.output_item.added"][..]
    );
}

#[tokio::test]
async fn unknown_response_error_reports_only_allowlisted_diagnostic_values() {
    let body = sse(&json!({
        "type":"response.failed",
        "response":{"error":{
            "code":"secret-shaped-unrecognized-code",
            "message":"private provider body text"
        }}
    }));
    let (endpoint, _received, server) = fixture("200 OK", "", &body);
    let adapter = OpenAiAdapter::new(
        ProviderId::from("openai"),
        endpoint.clone(),
        Arc::new(FixtureCredentials),
    );
    let events = adapter
        .stream(
            request(endpoint, "openai", vec![text(Role::User, "hi")]),
            CancellationToken::new(),
        )
        .await
        .expect("stream opens")
        .collect::<Vec<_>>()
        .await;
    server.join().expect("fixture joins");

    let error = events
        .iter()
        .find_map(|event| event.as_ref().err())
        .expect("unrecognized response error must fail the stream");
    let ProviderError::ProtocolDiagnostic { diagnostic, .. } = error else {
        panic!("unrecognized response error should include bounded context");
    };
    assert_eq!(diagnostic.http_status, Some(200));
    assert_eq!(diagnostic.event_type, "response.failed");
    assert_eq!(diagnostic.error_type, Some("other"));
    let safe_diagnostic = error.to_string();
    assert!(!safe_diagnostic.contains("secret-shaped-unrecognized-code"));
    assert!(!safe_diagnostic.contains("private provider body text"));
}

#[tokio::test]
async fn cancellation_discards_queued_text_usage_and_completed() {
    let body = format!(
        "{}{}",
        sse(&json!({"type":"response.output_text.delta","delta":"first"})),
        sse(
            &json!({"type":"response.completed","response":{"usage":{"input_tokens":1,"output_tokens":1}}})
        )
    );
    let (endpoint, _received, server) = fixture("200 OK", "", &body);
    let adapter = OpenAiAdapter::new(
        ProviderId::from("openai"),
        endpoint.clone(),
        Arc::new(FixtureCredentials),
    );
    let cancellation = CancellationToken::new();
    let stream = adapter
        .stream(
            request(endpoint, "openai", vec![text(Role::User, "hi")]),
            cancellation.clone(),
        )
        .await
        .expect("stream opens");
    let mut stream = Box::pin(stream);
    assert!(matches!(
        stream.next().await,
        Some(Ok(ProviderEvent::TextDelta(_)))
    ));
    cancellation.cancel();
    assert!(matches!(
        stream.next().await,
        Some(Err(ProviderError::Cancelled))
    ));
    assert!(stream.next().await.is_none());
    server.join().expect("fixture joins");
}

#[tokio::test]
async fn cross_host_redirect_is_not_followed() {
    let target = TcpListener::bind("127.0.0.1:0").expect("bind target listener");
    target
        .set_nonblocking(true)
        .expect("set target nonblocking");
    let target_url = format!(
        "http://localhost:{}/collect",
        target.local_addr().expect("target address").port()
    );
    let (endpoint, received, server) = fixture(
        "307 Temporary Redirect",
        &format!("location: {target_url}\r\n"),
        "",
    );
    let adapter = OpenAiAdapter::new(
        ProviderId::from("openai"),
        endpoint.clone(),
        Arc::new(FixtureCredentials),
    );
    let result = adapter
        .stream(
            request(endpoint, "openai", vec![text(Role::User, "private prompt")]),
            CancellationToken::new(),
        )
        .await;
    server.join().expect("redirect fixture joins");
    let original = received.recv().expect("original request captured");
    assert!(
        original
            .to_ascii_lowercase()
            .contains("authorization: bearer fixture-key")
    );
    assert!(original.contains("private prompt"));
    match result {
        Err(ProviderError::ProtocolDiagnostic { diagnostic, .. }) => {
            assert_eq!(diagnostic.http_status, Some(307));
            assert_eq!(diagnostic.event_type, "http_response");
        }
        _ => panic!("redirect response should retain safe HTTP protocol context"),
    }
    std::thread::sleep(Duration::from_millis(100));
    no_request(&target);
}

#[tokio::test]
async fn skips_unknown_sse_events_and_continues_streaming() {
    let body = [
        json!({"type":"response.queued"}),
        json!({"type":"response.output_text.delta","delta":"still streaming"}),
        json!({"type":"response.completed","response":{"usage":{"input_tokens":1,"output_tokens":2}}}),
    ]
    .into_iter()
    .map(|event| sse(&event))
    .collect::<String>();
    let (endpoint, _received, server) = fixture("200 OK", "", &body);
    let adapter = OpenAiAdapter::new(
        ProviderId::from("openai"),
        endpoint.clone(),
        Arc::new(FixtureCredentials),
    );
    let events = adapter
        .stream(
            request(endpoint, "openai", vec![text(Role::User, "hi")]),
            CancellationToken::new(),
        )
        .await
        .expect("stream opens")
        .collect::<Vec<_>>()
        .await;
    server.join().expect("fixture joins");

    assert!(events.iter().any(
        |event| matches!(event, Ok(ProviderEvent::TextDelta(text)) if text == "still streaming")
    ));
    assert!(matches!(events.last(), Some(Ok(ProviderEvent::Completed))));
    assert!(events.iter().all(Result::is_ok));
}

#[tokio::test]
async fn response_storage_is_disabled_by_default() {
    let body = sse(&json!({
        "type":"response.completed",
        "response":{"usage":{"input_tokens":1,"output_tokens":1}}
    }));
    let (endpoint, received, server) = fixture("200 OK", "", &body);
    let adapter = OpenAiAdapter::new(
        ProviderId::from("openai"),
        endpoint.clone(),
        Arc::new(FixtureCredentials),
    );
    adapter
        .stream(
            request(endpoint, "openai", vec![text(Role::User, "hi")]),
            CancellationToken::new(),
        )
        .await
        .expect("stream opens")
        .collect::<Vec<_>>()
        .await;
    server.join().expect("fixture joins");

    let request = received.recv().expect("request captured");
    assert_eq!(captured_body(&request)["store"], false);
}

#[tokio::test]
async fn response_storage_can_be_explicitly_enabled() {
    let body = sse(&json!({
        "type":"response.completed",
        "response":{"usage":{"input_tokens":1,"output_tokens":1}}
    }));
    let (endpoint, received, server) = fixture("200 OK", "", &body);
    let adapter = OpenAiAdapter::new(
        ProviderId::from("openai"),
        endpoint.clone(),
        Arc::new(FixtureCredentials),
    )
    .with_storage(true);
    adapter
        .stream(
            request(endpoint, "openai", vec![text(Role::User, "hi")]),
            CancellationToken::new(),
        )
        .await
        .expect("stream opens")
        .collect::<Vec<_>>()
        .await;
    server.join().expect("fixture joins");

    let request = received.recv().expect("request captured");
    assert_eq!(captured_body(&request)["store"], true);
}

#[tokio::test]
async fn configured_provider_id_is_used_for_route_validation() {
    let body = sse(&json!({
        "type":"response.completed",
        "response":{"usage":{"input_tokens":1,"output_tokens":1}}
    }));
    let (endpoint, _received, server) = fixture("200 OK", "", &body);
    let adapter = OpenAiAdapter::new(
        ProviderId::from("openai-compatible"),
        endpoint.clone(),
        Arc::new(FixtureCredentials),
    );
    let events = adapter
        .stream(
            request(endpoint, "openai-compatible", vec![text(Role::User, "hi")]),
            CancellationToken::new(),
        )
        .await
        .expect("configured provider id is accepted")
        .collect::<Vec<_>>()
        .await;
    server.join().expect("fixture joins");
    assert!(matches!(events.last(), Some(Ok(ProviderEvent::Completed))));
}

#[tokio::test]
async fn incomplete_response_emits_typed_incomplete_event() {
    let body = sse(&json!({
        "type":"response.incomplete",
        "response":{
            "usage":{"input_tokens":5,"output_tokens":3},
            "incomplete_details":{"reason":"max_output_tokens"}
        }
    }));
    let (endpoint, _received, server) = fixture("200 OK", "", &body);
    let adapter = OpenAiAdapter::new(
        ProviderId::from("openai"),
        endpoint.clone(),
        Arc::new(FixtureCredentials),
    );
    let events = adapter
        .stream(
            request(endpoint, "openai", vec![text(Role::User, "hi")]),
            CancellationToken::new(),
        )
        .await
        .expect("stream opens")
        .collect::<Vec<_>>()
        .await;
    server.join().expect("fixture joins");

    assert!(
        matches!(events.as_slice(), [Ok(ProviderEvent::Usage(usage)), Ok(ProviderEvent::Incomplete)] if usage.input == 5 && usage.output == 3)
    );
}
