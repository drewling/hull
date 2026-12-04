use crate::{
    Provider, ProviderError, ProviderEvent, ProviderId, ProviderRequest, Route, RouteId,
    adapters::{AuthError, CredentialSource, OpenAiAdapter, Secret},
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
async fn codex_refusals_never_dispatch_fallback_but_transient_failure_does() {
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
        let fallback_server = if status == 500 {
            let listener = fallback.try_clone().unwrap();
            Some(thread::spawn(move || {
                let (mut socket, _) = listener.accept().unwrap();
                let mut request = [0; 4096];
                let count = socket.read(&mut request).unwrap();
                assert!(String::from_utf8_lossy(&request[..count]).starts_with("GET /v1/models "));
                let body = r#"{"data":[{"id":"gpt-fallback"}]}"#;
                write!(
                    socket,
                    "HTTP/1.1 200 OK\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                )
                .unwrap();
            }))
        } else {
            None
        };
        let payload = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .encode(r#"{"https://api.openai.com/auth":{"chatgpt_account_id":"fixture-account"}}"#);
        let secret = Secret::new(format!("fixture.{payload}.signature"));
        let result = super::list_openai_models(
            &reqwest::Client::new(),
            &base_url,
            Some(&codex_url),
            &secret,
            &CancellationToken::new(),
        )
        .await;
        server.join().unwrap();
        if let Some(server) = fallback_server {
            server.join().unwrap();
            assert_eq!(result.unwrap().models[0].id, "gpt-fallback");
        } else {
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
}

#[tokio::test]
async fn model_discovery_uses_the_connected_route_credentials_and_returns_offered_ids() {
    let body = r#"{"data":[{"id":"gpt-offered"},{"id":"gpt-next"}]}"#;
    let (endpoint, received, server) = fixture("200 OK", "", body);
    let route = route(endpoint.clone(), "openai");
    let adapter = OpenAiAdapter::new(
        ProviderId::from("openai"),
        endpoint,
        Arc::new(FixtureCredentials),
    );

    let models = adapter
        .list_models(&route, CancellationToken::new())
        .await
        .expect("connected route lists offered models");
    let request = received.recv().expect("provider request captured");
    server.join().expect("fixture joins");

    assert_eq!(
        models
            .models
            .iter()
            .map(|model| model.id.as_str())
            .collect::<Vec<_>>(),
        ["gpt-offered", "gpt-next"]
    );
    assert_eq!(
        models.completeness,
        crate::ModelListCompleteness::Incomplete
    );
    assert!(request.starts_with("GET /v1/models HTTP/1.1"));
    assert!(
        request
            .to_ascii_lowercase()
            .contains("authorization: bearer fixture-key")
    );
}

#[tokio::test]
async fn subscription_model_discovery_uses_session_and_filters_unrelated_models() {
    let body = r#"{"data":[{"id":"gpt-account-model"},{"id":"gpt-embedding-3"},{"id":"other-family-new"},{"id":"gpt-hidden","visibility":"hidden"}]}"#;
    let (endpoint, received, server) = fixture("200 OK", "", body);
    let (sessions, reference) = super::super::openai_siwc::tests::catalog_session();
    let adapter = OpenAiAdapter::with_optional_timeouts(
        ProviderId::from("openai"),
        endpoint.clone(),
        super::OpenAiCredentials::Siwc(Arc::new(sessions)),
        Duration::from_secs(1),
        None,
    );
    let route = Route::new(
        RouteId::from("subscription"),
        ProviderId::from("openai"),
        endpoint,
        "gpt-test",
        Some(reference),
    );
    let models = adapter
        .list_models(&route, CancellationToken::new())
        .await
        .unwrap();
    let request = received.recv().unwrap();
    server.join().unwrap();
    assert_eq!(
        models
            .models
            .iter()
            .map(|model| model.id.as_str())
            .collect::<Vec<_>>(),
        ["gpt-account-model", "other-family-new"]
    );
    assert!(request.starts_with("GET /v1/models HTTP/1.1"));
    assert!(
        request
            .to_ascii_lowercase()
            .contains("authorization: bearer old-access-test")
    );
}

#[tokio::test]
async fn model_discovery_distinguishes_empty_from_malformed_catalogs() {
    for (body, valid) in [
        (r#"{"data":[]}"#, true),
        (r#"{"data":[{"id":"gpt-test"},{}]}"#, false),
        (r#"{"data":[{"id":""}]}"#, false),
        (
            r#"{"data":[{"id":"gpt-test"}],"has_more":"unknown"}"#,
            false,
        ),
        (r#"{"data":[],"has_more":null}"#, false),
    ] {
        let (endpoint, _received, server) = fixture("200 OK", "", body);
        let adapter = OpenAiAdapter::new(
            ProviderId::from("openai"),
            endpoint.clone(),
            Arc::new(FixtureCredentials),
        );
        let result = adapter
            .list_models(&route(endpoint, "openai"), CancellationToken::new())
            .await;
        server.join().expect("fixture joins");
        if valid {
            let catalog = result.expect("empty catalog is valid");
            assert!(catalog.models.is_empty());
            assert_eq!(
                catalog.completeness,
                crate::ModelListCompleteness::Incomplete
            );
        } else {
            assert!(matches!(result, Err(ProviderError::Protocol)));
        }
    }
}

#[tokio::test]
async fn model_discovery_does_not_claim_a_partial_response_is_complete() {
    let (endpoint, _received, server) = fixture(
        "200 OK",
        "",
        r#"{"data":[{"id":"gpt-test"}],"has_more":true}"#,
    );
    let adapter = OpenAiAdapter::new(
        ProviderId::from("openai"),
        endpoint.clone(),
        Arc::new(FixtureCredentials),
    );
    let catalog = adapter
        .list_models(&route(endpoint, "openai"), CancellationToken::new())
        .await
        .expect("partial catalog is explicit");
    server.join().expect("fixture joins");
    assert_eq!(
        catalog
            .models
            .iter()
            .map(|model| model.id.as_str())
            .collect::<Vec<_>>(),
        ["gpt-test"]
    );
    assert_eq!(
        catalog.completeness,
        crate::ModelListCompleteness::Incomplete
    );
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
    assert!(matches!(
        error,
        ProviderError::RateLimited { retry_after: None }
    ));
    assert!(!error.to_string().contains("private provider body text"));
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
    if usage.input == 4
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

#[test]
fn user_image_is_sent_as_a_data_url() {
    let bytes = b"image bytes".to_vec();
    for media_type in ["image/png", "image/jpeg"] {
        let artifact = hull_core::ArtifactRef {
            path: hull_core::ProjectRelativePath::new("images/test").unwrap(),
            content_hash: ContentHash::sha256(&bytes),
            media_type: Some(media_type.into()),
            integrity_commitment: None,
        };
        let message = Message::new(
            MessageId::new(),
            Role::User,
            vec![ContentBlock::Image {
                artifact: artifact.clone(),
            }],
        );
        let request = request("http://127.0.0.1:1".into(), "openai", vec![message])
            .with_images(vec![(artifact, bytes.clone())]);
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
        integrity_commitment: None,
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
        .with_images(vec![(artifact, bytes)]);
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

#[test]
fn request_body_omits_output_cap_when_none_is_configured() {
    let route = Route::new(
        RouteId::from("openai-no-cap"),
        ProviderId::from("openai"),
        "https://api.openai.com/v1",
        "gpt-6-luna",
        None,
    );
    let request = ProviderRequest::new(route, vec![text(Role::User, "hello")], Vec::new(), None);

    let body = super::request_body(&request, false).expect("build OpenAI request body");

    assert!(body.get("max_output_tokens").is_none());
}
