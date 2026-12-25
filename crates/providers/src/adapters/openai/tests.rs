use crate::{
    Provider, ProviderError, ProviderEvent, ProviderId, ProviderRequest, Route, RouteId,
    adapters::{AuthError, CredentialSource, OpenAiAdapter, OpenAiSiwcSessionManager, Secret},
};
use futures_util::StreamExt;
use hull_core::{
    ContentBlock, ContentHash, Message, MessageId, ProviderCallId, Role, ToolCall, ToolCallId,
    ToolOutcome, ToolResult, ToolSchema,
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
    )
}

fn request(endpoint: String, provider: &str, messages: Vec<Message>) -> ProviderRequest {
    ProviderRequest::new(route(endpoint, provider), messages, Vec::new(), Some(128))
}

#[test]
fn request_output_limit_stays_unset_for_siwc_and_configured_for_api_keys() {
    let api_key = OpenAiAdapter::new(
        ProviderId::from("api-key"),
        "https://api.openai.com/v1",
        Arc::new(FixtureCredentials),
    );
    let directory = tempfile::tempdir().unwrap();
    let siwc = OpenAiAdapter::with_siwc_and_timeouts(
        ProviderId::from("siwc"),
        Arc::new(OpenAiSiwcSessionManager::new(directory.path()).unwrap()),
        Duration::from_secs(1),
        None,
    );

    assert_eq!(
        api_key.request_output_limit(Some(8_000), Some(128_000)),
        Some(8_000)
    );
    assert_eq!(siwc.request_output_limit(Some(8_000), Some(128_000)), None);
}

#[test]
fn only_explicit_context_length_code_maps_to_context_window_error() {
    let nested_code = json!({
        "response": {
            "error": { "code": "context_length_exceeded" }
        }
    });
    assert!(matches!(
        super::stream::map_api_error(&nested_code),
        ProviderError::ContextWindowExceeded
    ));

    let top_level_code = json!({
        "error": { "code": "context_length_exceeded" }
    });
    assert!(matches!(
        super::stream::map_api_error(&top_level_code),
        ProviderError::ContextWindowExceeded
    ));

    let generic_invalid_request = json!({
        "response": {
            "error": {
                "code": "invalid_request_error",
                "message": "context length exceeded"
            }
        }
    });
    assert!(matches!(
        super::stream::map_api_error(&generic_invalid_request),
        ProviderError::InvalidRequest
    ));

    let status_without_code = json!({
        "response": {
            "status": 413,
            "error": { "message": "context length exceeded" }
        }
    });
    assert!(matches!(
        super::stream::map_api_error(&status_without_code),
        ProviderError::Protocol
    ));
}

#[tokio::test]
async fn http_context_limit_code_is_distinguished_from_other_bad_requests() {
    for (status, body, expected) in [
        (
            "400 Bad Request",
            r#"{"error":{"code":"context_length_exceeded","message":"too long"}}"#,
            crate::FailureKind::ContextWindowExceeded,
        ),
        (
            "422 Unprocessable Entity",
            r#"{"error":{"code":"context_length_exceeded"}}"#,
            crate::FailureKind::ContextWindowExceeded,
        ),
        (
            "400 Bad Request",
            r#"{"error":{"code":"invalid_request_error","message":"context length exceeded"}}"#,
            crate::FailureKind::InvalidRequest,
        ),
        (
            "400 Bad Request",
            "not json",
            crate::FailureKind::InvalidRequest,
        ),
    ] {
        let (endpoint, _received, server) = fixture(status, "", body);
        let adapter = OpenAiAdapter::new(
            ProviderId::from("openai"),
            endpoint.clone(),
            Arc::new(FixtureCredentials),
        );
        let result = adapter
            .stream(
                request(endpoint, "openai", vec![text(Role::User, "hi")]),
                CancellationToken::new(),
            )
            .await;
        let Err(error) = result else {
            panic!("expected HTTP error")
        };
        assert_eq!(error.failure_kind(), expected);
        server.join().expect("fixture joins");
    }
}

#[tokio::test]
async fn codex_failure_never_falls_back_to_another_endpoint() {
    use base64::Engine as _;
    for status in [401, 402, 403, 429, 500] {
        let codex = TcpListener::bind("127.0.0.1:0").unwrap();
        let fallback = TcpListener::bind("127.0.0.1:0").unwrap();
        let codex_url = format!("http://{}/codex/models", codex.local_addr().unwrap());
        let base_url = format!("http://{}/v1", fallback.local_addr().unwrap());
        let server = thread::spawn(move || {
            let (mut socket, _) = codex.accept().unwrap();
            let mut request = [0; 4096];
            let count = socket.read(&mut request).unwrap();
            assert!(String::from_utf8_lossy(&request[..count]).starts_with("GET /codex/models "));
            write!(
                socket,
                "HTTP/1.1 {status} error\r\ncontent-length: 0\r\nconnection: close\r\n\r\n"
            )
            .unwrap();
        });
        let payload = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .encode(r#"{"https://api.openai.com/auth":{"chatgpt_account_id":"fixture-account"}}"#);
        let secret = Secret::new(format!("fixture.{payload}.signature"));
        let result = super::list_openai_models(
            &reqwest::Client::new(),
            &base_url,
            Some((&codex_url, Some("fixture-account"))),
            &secret,
            &CancellationToken::new(),
        )
        .await;
        server.join().unwrap();
        assert!(
            matches!(result, Err(ProviderError::HttpResponse { status: actual, .. }) if actual == status)
        );
        fallback.set_nonblocking(true).unwrap();
        assert_eq!(
            fallback.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
    }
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
        send.send(String::from_utf8_lossy_owned(request))
            .expect("send captured request");
        write!(socket, "HTTP/1.1 {status}\r\n{headers}content-type: text/event-stream\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len()).expect("write response");
        socket.flush().expect("flush response");
    });
    (endpoint, receive, thread)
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

fn sse(event: &Value) -> String {
    format!("data: {event}\n\n")
}

#[tokio::test]
async fn codex_search_reads_completed_event_and_rejects_incomplete_streams() {
    for (event, expected) in [
        (
            json!({"type":"response.completed", "response":{"output":[]}}),
            true,
        ),
        (json!({"type":"response.incomplete"}), false),
    ] {
        let (endpoint, _requests, server) = fixture("200 OK", "", &sse(&event));
        let response = reqwest::get(endpoint).await.expect("fixture response");
        let result = super::codex_search_response(response, CancellationToken::new()).await;
        assert_eq!(result.is_ok(), expected);
        server.join().expect("fixture finished");
    }
}

#[tokio::test]
async fn codex_search_rejects_an_oversized_event_before_parsing() {
    let event = json!({
        "type": "response.completed",
        "padding": "x".repeat(crate::adapters::shared::MAX_PROVIDER_RESPONSE_BYTES),
        "response": {"output": []}
    });
    let (endpoint, _requests, server) = fixture("200 OK", "", &sse(&event));
    let response = reqwest::get(endpoint).await.expect("fixture response");

    assert!(matches!(
        super::codex_search_response(response, CancellationToken::new()).await,
        Err(ProviderError::Protocol)
    ));
    server.join().expect("fixture finished");
}

#[tokio::test]
async fn codex_search_uses_completed_items_when_terminal_response_is_sparse() {
    let body = [
        json!({
            "type": "response.output_item.done",
            "output_index": 0,
            "item": {
                "type": "web_search_call",
                "action": {"type": "search", "sources": [
                    {"type": "url", "url": "https://example.com/first"},
                    {"type": "url", "url": "https://example.com/second"}
                ]}
            }
        }),
        json!({
            "type": "response.output_item.done",
            "output_index": 1,
            "item": {"type": "message", "content": [{
                "text": "First. Second.",
                "annotations": [
                    {"type": "url_citation", "url": "https://example.com/first", "title": "First", "start_index": 0, "end_index": 5},
                    {"type": "url_citation", "url": "https://example.com/second", "title": "Second", "start_index": 7, "end_index": 13}
                ]
            }]}
        }),
        json!({"type": "response.completed", "response": {"output": []}}),
    ]
    .into_iter()
    .map(|event| sse(&event))
    .collect::<String>();
    let (endpoint, _requests, server) = fixture("200 OK", "", &body);
    let response = reqwest::get(endpoint).await.expect("fixture response");
    let response = super::codex_search_response(response, CancellationToken::new())
        .await
        .expect("sparse terminal response preserves completed output items");
    server.join().expect("fixture finished");

    let results = super::parse_openai_native_results(&response, 2).unwrap();
    assert_eq!(results.len(), 2);
    assert_eq!(results[0].url, "https://example.com/first");
    assert_eq!(results[1].url, "https://example.com/second");
}

fn captured_body(request: &str) -> Value {
    let (_, body) = request.split_once("\r\n\r\n").expect("request body");
    serde_json::from_str(body).expect("JSON request body")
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
    if usage.context_total == Some(7)
        && usage.input == 4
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
    assert!(!request.to_ascii_lowercase().contains("chatgpt-account-id"));
    assert!(
        !request
            .to_ascii_lowercase()
            .contains("originator: codex_cli_rs")
    );
}

#[tokio::test]
async fn distinguishes_ended_and_malformed_streams_without_payloads() {
    for (body, expected) in [
        (sse(&json!({"type":"response.created"})), "before_output"),
        (
            sse(&json!({"type":"response.output_text.delta","delta":""})),
            "before_output",
        ),
        (
            sse(&json!({"type":"response.reasoning_summary_text.delta","delta":"summary"})),
            "after_output",
        ),
        (
            sse(&json!({"type":"response.output_text.delta","delta":"partial"})),
            "after_output",
        ),
        (
            sse(&json!({"type":"response.output_text.delta","delta":42})),
            "malformed",
        ),
        (
            sse(
                &json!({"type":"response.function_call_arguments.delta","output_index":1,"delta":"private marker"}),
            ),
            "invalid_tool",
        ),
        ("data: {not json}\n\n".to_owned(), "malformed"),
    ] {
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
        let Some(Err(error)) = events.into_iter().last() else {
            panic!("expected a stream error");
        };
        match expected {
            "before_output" => assert!(matches!(
                error,
                ProviderError::StreamEnded {
                    after_activity: false
                }
            )),
            "after_output" => assert!(matches!(
                error,
                ProviderError::StreamEnded {
                    after_activity: true
                }
            )),
            "invalid_tool" => {
                assert!(matches!(error, ProviderError::MalformedToolCall));
                assert!(!error.response_reason().contains("private marker"));
            }
            "malformed" => assert!(matches!(error, ProviderError::MalformedResponse)),
            _ => unreachable!(),
        }
    }
}

#[test]
fn user_image_is_sent_as_a_data_url() {
    let bytes = b"image bytes".to_vec();
    for media_type in ["image/png", "image/jpeg"] {
        let artifact = hull_core::ArtifactRef {
            path: hull_core::ProjectRelativePath::new("images/test").unwrap(),
            content_hash: ContentHash::sha256(&bytes),
            media_type: Some(media_type.into()),
        };
        let message = Message::new(
            MessageId::new(),
            Role::User,
            vec![ContentBlock::Image {
                artifact: artifact.clone(),
            }],
        );
        let request = request("http://127.0.0.1:1".into(), "openai", vec![message])
            .with_images(vec![(artifact, bytes.clone().into())]);
        let body = super::request_body(&request, false).unwrap();
        assert_eq!(
            body["input"][0]["content"][0]["image_url"],
            format!("data:{media_type};base64,aW1hZ2UgYnl0ZXM=")
        );
    }
}

#[test]
fn user_file_keeps_name_and_bytes_in_responses_input() {
    let bytes = b"original file\0bytes".to_vec();
    let artifact = hull_core::ArtifactRef {
        path: hull_core::ProjectRelativePath::new("attachments/test").unwrap(),
        content_hash: ContentHash::sha256(&bytes),
        media_type: Some("application/octet-stream".into()),
    };
    let message = Message::new(
        MessageId::new(),
        Role::User,
        vec![ContentBlock::File {
            artifact: artifact.clone(),
            name: "notes.bin".into(),
        }],
    );
    let request = request("http://127.0.0.1:1".into(), "openai", vec![message])
        .with_images(vec![(artifact, bytes.into())]);
    let body = super::request_body(&request, false).unwrap();
    assert_eq!(body["input"][0]["content"][0]["type"], "input_file");
    assert_eq!(body["input"][0]["content"][0]["filename"], "notes.bin");
    assert_eq!(
        body["input"][0]["content"][0]["file_data"],
        "data:application/octet-stream;base64,b3JpZ2luYWwgZmlsZQBieXRlcw=="
    );
    assert!(matches!(
        super::request_body(&request, true),
        Err(ProviderError::UnsupportedFile)
    ));
}

#[test]
fn text_and_pdf_files_reach_responses_input_as_text_and_pdf() {
    for (bytes, expected) in [
        (
            &b"plain notes"[..],
            ("input_text", "text", "Attached file file:\nplain notes"),
        ),
        (
            &b"%PDF-bytes"[..],
            (
                "input_file",
                "file_data",
                "data:application/pdf;base64,JVBERi1ieXRlcw==",
            ),
        ),
    ] {
        let artifact = hull_core::ArtifactRef {
            path: hull_core::ProjectRelativePath::new("attachments/test").unwrap(),
            content_hash: ContentHash::sha256(bytes),
            media_type: Some("application/octet-stream".into()),
        };
        let message = Message::new(
            MessageId::new(),
            Role::User,
            vec![ContentBlock::File {
                artifact: artifact.clone(),
                name: "file".into(),
            }],
        );
        let request = request("http://127.0.0.1:1".into(), "openai", vec![message])
            .with_images(vec![(artifact, bytes.to_vec().into())]);
        let body = super::request_body(&request, false).unwrap();
        let part = &body["input"][0]["content"][0];
        assert_eq!(part["type"], expected.0);
        assert_eq!(part[expected.1], expected.2);
    }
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
            text(Role::HookNote, "must not be sent to the provider"),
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
    assert!(
        !body
            .to_string()
            .contains("must not be sent to the provider")
    );
    assert_eq!(body["input"][0]["call_id"], "call_native_123");
    assert_eq!(body["input"][1]["call_id"], "call_native_123");
}

#[tokio::test]
async fn openai_sends_readable_tool_names_and_descriptions_and_dispatches_them() {
    let body = [
        json!({"type":"response.output_item.added","output_index":0,"item":{"type":"function_call","call_id":"call-dot","name":"project__create_seat"}}),
        json!({"type":"response.output_item.done","output_index":0,"item":{"type":"function_call","call_id":"call-dot","name":"project__create_seat","arguments":"{}"}}),
        json!({"type":"response.completed","response":{"usage":{"input_tokens":1,"output_tokens":1}}}),
    ].into_iter().map(|event| sse(&event)).collect::<String>();
    let (endpoint, received, server) = fixture("200 OK", "", &body);
    let schema = |name: &str| ToolSchema {
        name: name.to_owned(),
        version: 1,
        schema: json!({"type":"object","description":"Adds a seat.","properties":{}}),
        schema_hash: ContentHash::sha256(name.as_bytes()),
    };
    let adapter = OpenAiAdapter::new(
        ProviderId::from("openai"),
        endpoint.clone(),
        Arc::new(FixtureCredentials),
    );
    let request = ProviderRequest::new(
        route(endpoint, "openai"),
        vec![text(Role::User, "validate names")],
        vec![schema("project.create_seat")],
        Some(128),
    );

    let events = adapter
        .stream(request, CancellationToken::new())
        .await
        .expect("readable names should stream")
        .collect::<Vec<_>>()
        .await;
    server.join().expect("fixture joins");
    let request = received.recv().expect("request captured");
    let tool = &captured_body(&request)["tools"][0];
    assert_eq!(tool["name"], "project__create_seat");
    assert_eq!(tool["description"], "Adds a seat.");
    assert!(tool["parameters"].get("description").is_none());
    assert!(events.iter().any(|event| matches!(event,
        Ok(ProviderEvent::ToolCallComplete { name, wire_name, provider_call_id, .. })
            if name == "project.create_seat"
                && wire_name == "project__create_seat"
                && provider_call_id.as_str() == "call-dot"
    )));
}

#[tokio::test]
async fn openai_tool_name_collisions_stay_distinct_and_dispatch_to_the_called_tool() {
    let schema = |name: &str| ToolSchema {
        name: name.to_owned(),
        version: 1,
        schema: json!({"type":"object"}),
        schema_hash: ContentHash::sha256(name.as_bytes()),
    };
    let tools = [schema("a.b"), schema("a__b")];
    let names = crate::adapters::shared::WireToolNames::new(&tools).expect("distinct names");
    let dotted = names.wire("a.b");
    assert_ne!(dotted, "a__b");
    assert_eq!(names.wire("a__b"), "a__b");
    assert!(dotted.starts_with("a_b_") && dotted.len() <= 64);
    assert_eq!(names.get(&dotted).map(String::as_str), Some("a.b"));
    assert_eq!(names.get("a__b").map(String::as_str), Some("a__b"));
}

#[test]
fn responses_replay_keeps_the_wire_name_from_the_original_tool_catalog() {
    let (original_wire_name, call, result, tool) =
        crate::adapters::shared::wire_name_replay_fixture();
    assert_ne!(original_wire_name, "a__b");
    let continuation = ProviderRequest::new(
        route("http://127.0.0.1:1".into(), "openai"),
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
        vec![tool],
        Some(128),
    );

    let body = super::request_body(&continuation, false).expect("valid continuation");
    assert_eq!(body["input"][0]["name"], original_wire_name);
    assert_eq!(body["input"][1]["type"], "function_call_output");
    assert_eq!(body["input"][1]["call_id"], "call-1");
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
async fn output_limit_incomplete_response_is_a_max_tokens_error() {
    let body = [
        json!({"type":"response.output_item.added","output_index":0,"item":{"type":"function_call","call_id":"call-1","name":"lookup"}}),
        json!({"type":"response.output_item.done","output_index":0,"item":{"type":"function_call","call_id":"call-1","name":"lookup","arguments":"{","status":"incomplete"}}),
        json!({
        "type":"response.incomplete",
        "response":{
            "usage":{"input_tokens":5,"output_tokens":3},
            "incomplete_details":{"reason":"max_output_tokens"}
        }
    })].iter().map(sse).collect::<String>();
    let (endpoint, _received, server) = fixture("200 OK", "", &body);
    let adapter = OpenAiAdapter::new(
        ProviderId::from("openai"),
        endpoint.clone(),
        Arc::new(FixtureCredentials),
    );
    let events = adapter
        .stream(
            ProviderRequest::new(
                route(endpoint, "openai"),
                vec![text(Role::User, "hi")],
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
        .expect("stream opens")
        .collect::<Vec<_>>()
        .await;
    server.join().expect("fixture joins");

    assert!(
        matches!(events.as_slice(), [Ok(ProviderEvent::ToolCallStarted { .. }), Ok(ProviderEvent::Usage(usage)), Err(ProviderError::MaxTokens { max_output_tokens: 0 })] if usage.input == 5 && usage.output == 3)
    );
}

#[test]
fn responses_request_carries_the_conversation_cache_key_only_when_set() {
    let plain = request(
        "http://localhost".to_owned(),
        "openai",
        vec![text(Role::User, "hi")],
    );
    assert!(
        super::request::request_body(&plain, false)
            .unwrap()
            .get("prompt_cache_key")
            .is_none()
    );

    for siwc in [false, true] {
        let keyed = request(
            "http://localhost".to_owned(),
            "openai",
            vec![text(Role::User, "hi")],
        )
        .with_cache_key("seat-1");
        let body = super::request::request_body(&keyed, siwc).unwrap();
        assert_eq!(body["prompt_cache_key"], "seat-1");
    }
}

#[tokio::test]
async fn reasoning_items_are_replayed_in_order_with_the_matching_tool_result() {
    let reasoning =
        json!({"type":"reasoning","id":"rs_1","summary":[],"encrypted_content":"opaque"});
    let body = [
        json!({"type":"response.output_item.done","output_index":0,"item":reasoning}),
        json!({"type":"response.output_item.added","output_index":1,"item":{"type":"function_call","call_id":"call-1","name":"lookup"}}),
        json!({"type":"response.output_item.done","output_index":1,"item":{"type":"function_call","call_id":"call-1","name":"lookup","arguments":"{}"}}),
        json!({"type":"response.completed","response":{"usage":{"input_tokens":1,"output_tokens":1}}}),
    ].into_iter().map(|event| sse(&event)).collect::<String>();
    let (endpoint, received, server) = fixture("200 OK", "", &body);
    let adapter = OpenAiAdapter::new(
        ProviderId::from("openai"),
        endpoint.clone(),
        Arc::new(FixtureCredentials),
    );
    let tool = ToolSchema {
        name: "lookup".to_owned(),
        version: 1,
        schema: json!({"type":"object"}),
        schema_hash: ContentHash::sha256(b"lookup"),
    };
    let first = ProviderRequest::new(
        route(endpoint, "openai"),
        vec![text(Role::User, "go")],
        vec![tool],
        Some(128),
    );
    let events = adapter
        .stream(first, CancellationToken::new())
        .await
        .expect("first request streams")
        .collect::<Vec<_>>()
        .await;
    server.join().expect("fixture joins");
    let sent = captured_body(&received.recv().expect("request captured"));
    assert_eq!(sent["include"], json!(["reasoning.encrypted_content"]));
    assert_eq!(sent["store"], json!(false));

    // The runtime attaches the items that precede a call to that call; replay it here.
    let items = events
        .into_iter()
        .filter_map(|event| match event {
            Ok(ProviderEvent::ReasoningItem(item)) => Some(item),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(items, vec![reasoning.clone()]);
    let id = ToolCallId::new();
    let call = ToolCall::new(id, "lookup", json!({}))
        .expect("valid tool call")
        .with_provider_call_id(ProviderCallId::new("call-1").expect("valid id"))
        .with_provider_reasoning(items);
    let result = ToolResult::new(
        id,
        ToolOutcome::Success {
            content: vec![ContentBlock::Text {
                text: "found".to_owned(),
            }],
        },
    );
    let second = request(
        "http://127.0.0.1:1".to_owned(),
        "openai",
        vec![
            text(Role::User, "go"),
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
    let body = super::request_body(&second, true).expect("valid replay");
    assert_eq!(body["input"][1], reasoning);
    assert_eq!(body["input"][2]["type"], "function_call");
    assert_eq!(body["input"][3]["type"], "function_call_output");
    assert_eq!(body["input"][3]["call_id"], "call-1");
}

#[tokio::test]
async fn asks_for_a_reasoning_summary_and_streams_its_parts_apart() {
    let body = format!(
        "{}{}{}{}{}",
        sse(&json!({"type":"response.reasoning_summary_part.added","summary_index":0})),
        sse(&json!({"type":"response.reasoning_summary_text.delta","delta":"Check the parser."})),
        sse(&json!({"type":"response.reasoning_summary_part.added","summary_index":1})),
        sse(&json!({"type":"response.reasoning_summary_text.delta","delta":"Then the tests."})),
        sse(
            &json!({"type":"response.completed","response":{"usage":{"input_tokens":1,"output_tokens":1}}})
        )
    );
    let (endpoint, received, server) = fixture("200 OK", "", &body);
    let adapter = OpenAiAdapter::new(
        ProviderId::from("openai"),
        endpoint.clone(),
        Arc::new(FixtureCredentials),
    );
    let mut chosen = route(endpoint, "openai");
    chosen.service_tier = Some("priority".to_owned());
    let request = ProviderRequest::new(chosen, vec![text(Role::User, "hi")], Vec::new(), Some(128))
        .with_effort(Some("high".to_owned()));
    let events = adapter
        .stream(request, CancellationToken::new())
        .await
        .expect("stream opens")
        .collect::<Vec<_>>()
        .await;
    server.join().expect("fixture joins");
    let summary: String = events
        .iter()
        .filter_map(|event| match event {
            Ok(ProviderEvent::ReasoningSummaryDelta(delta)) => Some(delta.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(summary, "Check the parser.\n\nThen the tests.");
    let body = captured_body(&received.recv().expect("request captured"));
    assert_eq!(body["reasoning"], json!({"effort":"high","summary":"auto"}));
    assert_eq!(body["service_tier"], "priority");
}

#[tokio::test]
async fn failed_responses_keep_the_provider_message_without_echoing_the_credential() {
    for (error, shown) in [
        (
            json!({"code":"invalid_request_error","message":"Unsupported parameter: reasoning.effort"}),
            Some("Unsupported parameter: reasoning.effort"),
        ),
        (
            json!({"code":"server_error","message":"key fixture-key rejected"}),
            None,
        ),
    ] {
        let body = sse(&json!({"type":"response.failed","response":{"error":error}}));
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
        let Some(Err(error)) = events.into_iter().last() else {
            panic!("expected a stream error");
        };
        let rendered = error.to_string();
        match shown {
            Some(message) => {
                assert_eq!(error.failure_kind(), crate::FailureKind::InvalidRequest);
                assert!(rendered.contains(message), "{rendered}");
            }
            None => {
                assert_eq!(error.failure_kind(), crate::FailureKind::Transient);
                assert!(!rendered.contains("fixture-key"), "{rendered}");
            }
        }
    }
}

#[test]
fn siwc_instructions_join_system_text_with_newlines() {
    let messages = [
        Message::from_text(Role::System, "ab"),
        Message::from_text(Role::User, "ignored"),
        Message::from_text(Role::System, "cd"),
    ];
    assert_eq!(super::system_instructions(&messages), "ab\ncd");
}

#[tokio::test]
async fn reports_total_without_optional_cache_write() {
    let body = sse(&json!({"type":"response.completed","response":{"usage":{
        "input_tokens": 100, "output_tokens": 3,
        "input_tokens_details": {"cached_tokens": 40}
    }}}));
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
        .unwrap()
        .collect::<Vec<_>>()
        .await;
    server.join().unwrap();
    assert!(
        matches!(events.first(), Some(Ok(ProviderEvent::Usage(usage))) if usage.context_total == Some(100) && usage.input == 60 && usage.cache_read == Some(40) && usage.cache_write.is_none())
    );
}

/// One conversation over the socket: what is sent when the server still has the last reply, when
/// it says it does not, and when it has closed the connection.
#[tokio::test]
async fn a_conversation_sends_only_new_items_over_its_socket() {
    use futures_util::SinkExt;
    use tokio_tungstenite::tungstenite::Message as Frame;

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let ponged = Arc::new(tokio::sync::Notify::new());
    let pong_seen = ponged.clone();
    let server = tokio::spawn(async move {
        let call =
            json!({"type":"function_call","call_id":"call_1","name":"lookup","arguments":"{}"});
        let completed = |id: &str| json!({"type":"response.completed","response":{"id":id}});
        let replies = [
            vec![
                vec![
                    json!({"type":"response.output_item.added","output_index":0,"item":call}),
                    json!({"type":"response.output_item.done","output_index":0,"item":call}),
                    completed("r1"),
                ],
                vec![
                    json!({"type":"response.output_text.delta","delta":"found"}),
                    completed("r2"),
                ],
                vec![json!({"type":"error","error":{"code":"previous_response_not_found"}})],
            ],
            vec![vec![completed("r3")]],
            vec![vec![completed("r4")]],
        ];
        let mut frames = Vec::new();
        for connection in replies {
            let (stream, _) = listener.accept().await.unwrap();
            let mut socket = tokio_tungstenite::accept_async(stream).await.unwrap();
            for events in connection {
                let frame = socket.next().await.unwrap().unwrap().into_text().unwrap();
                frames.push(serde_json::from_str::<Value>(frame.as_str()).unwrap());
                for event in events {
                    socket.send(Frame::text(event.to_string())).await.unwrap();
                }
                // Between turns the connection is still read, or the server would drop it.
                if frames.len() == 1 {
                    socket.send(Frame::Ping(Default::default())).await.unwrap();
                    let answer = tokio::time::timeout(Duration::from_secs(5), socket.next());
                    assert!(answer.await.unwrap().unwrap().unwrap().is_pong());
                    pong_seen.notify_one();
                }
            }
        }
        frames
    });
    let mut adapter = OpenAiAdapter::new(
        ProviderId::from("openai"),
        "https://api.openai.com/v1",
        Arc::new(FixtureCredentials),
    );
    adapter.socket = Some(super::SocketRoute {
        client: crate::adapters::upgrade_client(Duration::from_secs(5)),
        url,
        idle_timeout: Some(Duration::from_secs(20)),
        sockets: super::socket::Sockets::default(),
    });

    let call_id = ToolCallId::new();
    let call = ToolCall::new(call_id, "lookup", json!({}))
        .unwrap()
        .with_provider_call_id(ProviderCallId::new("call_1").unwrap());
    let found = ToolOutcome::Success {
        content: vec![ContentBlock::Text {
            text: "found".to_owned(),
        }],
    };
    // Large enough that the socket's buffers are let go after it; what follows still reuses it.
    let mut messages = vec![text(Role::User, &"look it up ".repeat(30_000))];
    let turns = [
        vec![],
        vec![
            Message::new(
                MessageId::new(),
                Role::Assistant,
                vec![ContentBlock::ToolCall(call)],
            ),
            Message::new(
                MessageId::new(),
                Role::Tool,
                vec![ContentBlock::ToolResult(ToolResult::new(call_id, found))],
            ),
        ],
        vec![text(Role::Assistant, "found"), text(Role::User, "again")],
        vec![text(Role::User, "and again")],
    ];
    for (number, turn) in turns.into_iter().enumerate() {
        // The second turn must not overtake the pong the idle connection owes.
        if number == 1 {
            ponged.notified().await;
        }
        messages.extend(turn);
        let lookup = ToolSchema {
            name: "lookup".to_owned(),
            version: 1,
            schema: json!({"type":"object"}),
            schema_hash: ContentHash::sha256(b"lookup"),
        };
        let request = ProviderRequest::new(
            route("https://api.openai.com/v1".to_owned(), "openai"),
            messages.clone(),
            vec![lookup],
            None,
        )
        .with_cache_key("seat");
        let events: Vec<_> = adapter
            .stream(request, CancellationToken::new())
            .await
            .unwrap()
            .collect()
            .await;
        assert!(matches!(events.last(), Some(Ok(ProviderEvent::Completed))));
    }

    let sent: Vec<_> = server
        .await
        .unwrap()
        .iter()
        .map(|frame| {
            (
                frame["previous_response_id"].as_str().map(str::to_owned),
                frame["input"].as_array().unwrap().len(),
            )
        })
        .collect();
    let after = |id: &str| Some(id.to_owned());
    // Full; the tool output; the next question; full after the refusal; full on a new connection.
    assert_eq!(
        sent,
        [
            (None, 1),
            (after("r1"), 1),
            (after("r2"), 1),
            (None, 5),
            (None, 6)
        ]
    );
}

/// A large request over the socket: one the server stops reading goes again on a new connection,
/// and one still draining when it has all been handed over is waited for.
#[tokio::test]
async fn a_socket_request_is_resent_only_when_it_stops_moving() {
    use futures_util::SinkExt;
    use tokio_tungstenite::tungstenite::Message as Frame;

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    // On its own thread and clock, so the test can jump the client's.
    let listener = listener.into_std().unwrap();
    let (held, waiting) = std::sync::mpsc::channel();
    let (reply, replying) = std::sync::mpsc::channel::<()>();
    std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async move {
            let listener = tokio::net::TcpListener::from_std(listener).unwrap();
            let mut kept = Vec::new();
            for connection in 0..3 {
                let (stream, _) = listener.accept().await.unwrap();
                let mut socket = tokio_tungstenite::accept_async(stream).await.unwrap();
                match connection {
                    // Never reads the request.
                    0 => {}
                    // Reads it only when told, as if it were still on its way.
                    2 => {
                        held.send(()).unwrap();
                        replying.recv().unwrap();
                        let _ = socket.next().await;
                    }
                    _ => {
                        let _ = socket.next().await;
                    }
                }
                if connection > 0 {
                    let done = json!({"type":"response.completed","response":{"id":"r"}});
                    socket.send(Frame::text(done.to_string())).await.unwrap();
                }
                kept.push(socket);
            }
            std::future::pending::<()>().await;
        });
    });
    let mut adapter = OpenAiAdapter::new(
        ProviderId::from("openai"),
        "https://api.openai.com/v1",
        Arc::new(FixtureCredentials),
    );
    adapter.socket = Some(super::SocketRoute {
        client: crate::adapters::upgrade_client(Duration::from_secs(5)),
        url,
        idle_timeout: Some(Duration::from_secs(300)),
        sockets: super::socket::Sockets::default(),
    });
    let adapter = Arc::new(adapter);
    let send = |key: &str, length| {
        let adapter = Arc::clone(&adapter);
        let request = ProviderRequest::new(
            route("https://api.openai.com/v1".to_owned(), "openai"),
            vec![text(Role::User, &"x".repeat(length))],
            vec![],
            None,
        )
        .with_cache_key(key);
        tokio::spawn(async move {
            adapter
                .stream(request, CancellationToken::new())
                .await
                .map(drop)
        })
    };

    send("stuck", 8 * 1024 * 1024).await.unwrap().unwrap();

    let slow = send("slow", 200 * 1024);
    tokio::task::spawn_blocking(move || waiting.recv_timeout(Duration::from_secs(10)))
        .await
        .unwrap()
        .unwrap();
    tokio::time::pause();
    for _ in 0..30 {
        tokio::time::advance(Duration::from_secs(1)).await;
        // A pending blocking task also stops the clock from jumping by itself.
        tokio::task::spawn_blocking(|| std::thread::sleep(Duration::from_millis(10)))
            .await
            .unwrap();
    }
    assert!(!slow.is_finished(), "the draining request was cut off");
    tokio::time::resume();
    reply.send(()).unwrap();
    slow.await.unwrap().unwrap();
}

/// An upgrade that is never answered times out, and a kept connection that goes silent after
/// taking a request, while still answering pings, is not sent that request again.
#[tokio::test]
async fn a_silent_server_times_out_without_the_request_being_sent_again() {
    use futures_util::SinkExt;
    use tokio_tungstenite::tungstenite::Message as Frame;

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let connections = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let accepted = Arc::clone(&connections);
    tokio::spawn(async move {
        let mut unanswered = Vec::new();
        loop {
            let (stream, _) = listener.accept().await.unwrap();
            // The first upgrade gets no answer.
            if accepted.fetch_add(1, std::sync::atomic::Ordering::Relaxed) == 0 {
                unanswered.push(stream);
                continue;
            }
            tokio::spawn(async move {
                let mut socket = tokio_tungstenite::accept_async(stream).await.unwrap();
                socket.next().await;
                let done = json!({"type":"response.completed","response":{"id":"r"}});
                socket.send(Frame::text(done.to_string())).await.unwrap();
                // Reading answers pings.
                while socket.next().await.is_some() {}
            });
        }
    });
    let mut adapter = OpenAiAdapter::new(
        ProviderId::from("openai"),
        "https://api.openai.com/v1",
        Arc::new(FixtureCredentials),
    );
    adapter.socket = Some(super::SocketRoute {
        client: crate::adapters::upgrade_client(Duration::from_secs(5)),
        url,
        idle_timeout: Some(Duration::from_secs(1)),
        sockets: super::socket::Sockets::default(),
    });
    let send = || {
        let request = ProviderRequest::new(
            route("https://api.openai.com/v1".to_owned(), "openai"),
            vec![text(Role::User, "hello")],
            vec![],
            None,
        )
        .with_cache_key("k");
        adapter.stream(request, CancellationToken::new())
    };

    assert!(matches!(send().await, Err(ProviderError::TimedOut { .. })));
    let mut reply = send().await.unwrap();
    while reply.next().await.is_some() {}
    assert!(matches!(send().await, Err(ProviderError::TimedOut { .. })));
    assert_eq!(connections.load(std::sync::atomic::Ordering::Relaxed), 2);
}
