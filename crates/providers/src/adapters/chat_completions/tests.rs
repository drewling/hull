use crate::ProviderError;

use super::ChatCompletionsAdapter;
use crate::{
    Provider, ProviderEvent, ProviderId, ProviderRequest, Route, RouteId,
    adapters::{AuthError, CredentialSource, Secret},
};
use futures_util::StreamExt;
use hull_core::{ContentBlock, ContentHash, Message, MessageId, Role, ToolSchema};
use serde_json::{Value, json};
use std::{
    io::{Read, Write},
    net::TcpListener,
    sync::{Arc, mpsc},
    thread,
    time::Duration,
};
use tokio_util::sync::CancellationToken;

#[test]
fn user_image_is_sent_in_multimodal_content() {
    let bytes = b"image bytes".to_vec();
    let artifact = hull_core::ArtifactRef {
        path: hull_core::ProjectRelativePath::new("images/test.png").unwrap(),
        content_hash: ContentHash::sha256(&bytes),
        media_type: Some("image/png".into()),
    };
    let message = Message::new(
        MessageId::new(),
        Role::User,
        vec![
            ContentBlock::Text {
                text: "Look".into(),
            },
            ContentBlock::Image {
                artifact: artifact.clone(),
            },
        ],
    );
    let route = Route::new(
        RouteId::from("test"),
        ProviderId::from("compatible"),
        "https://example.com",
        "model",
        None,
    );
    let request = ProviderRequest::new(route, vec![message], vec![], None)
        .with_images(vec![(artifact, bytes.into())]);
    let body = super::request_body(&request).unwrap();
    assert_eq!(body["messages"][0]["content"][0]["text"], "Look");
    assert_eq!(
        body["messages"][0]["content"][1]["image_url"]["url"],
        "data:image/png;base64,aW1hZ2UgYnl0ZXM="
    );
}

#[test]
fn unsupported_file_is_rejected_before_request() {
    let bytes = vec![0xff, 0xfe];
    let artifact = hull_core::ArtifactRef {
        path: hull_core::ProjectRelativePath::new("attachments/file").unwrap(),
        content_hash: ContentHash::sha256(&bytes),
        media_type: Some("application/octet-stream".into()),
    };
    let message = Message::new(
        MessageId::new(),
        Role::User,
        vec![ContentBlock::File {
            artifact: artifact.clone(),
            name: "file.bin".into(),
        }],
    );
    let route = Route::new(
        RouteId::from("test"),
        ProviderId::from("compatible"),
        "https://example.com",
        "model",
        None,
    );
    let request = ProviderRequest::new(route, vec![message], vec![], None)
        .with_images(vec![(artifact, bytes.into())]);
    let error = super::request_body(&request).unwrap_err();
    assert!(matches!(error, crate::ProviderError::UnsupportedFile));
    assert_eq!(
        error.to_string(),
        "This provider can’t accept this file. Choose another provider or file."
    );

    let text = b"plain notes".to_vec();
    let text_artifact = hull_core::ArtifactRef {
        path: hull_core::ProjectRelativePath::new("attachments/text").unwrap(),
        content_hash: ContentHash::sha256(&text),
        media_type: Some("application/octet-stream".into()),
    };
    let text_message = Message::new(
        MessageId::new(),
        Role::User,
        vec![ContentBlock::File {
            artifact: text_artifact.clone(),
            name: "notes.txt".into(),
        }],
    );
    let text_route = Route::new(
        RouteId::from("test"),
        ProviderId::from("compatible"),
        "https://example.com",
        "model",
        None,
    );
    let text_request = ProviderRequest::new(text_route, vec![text_message], vec![], None)
        .with_images(vec![(text_artifact, text.into())]);
    let body = super::request_body(&text_request).unwrap();
    assert_eq!(
        body["messages"][0]["content"],
        "Attached file notes.txt:\nplain notes"
    );

    let bytes = b"%PDF-bytes".to_vec();
    let artifact = hull_core::ArtifactRef {
        path: hull_core::ProjectRelativePath::new("attachments/pdf").unwrap(),
        content_hash: ContentHash::sha256(&bytes),
        media_type: Some("application/octet-stream".into()),
    };
    let message = Message::new(
        MessageId::new(),
        Role::User,
        vec![ContentBlock::File {
            artifact: artifact.clone(),
            name: "document.pdf".into(),
        }],
    );
    let route = Route::new(
        RouteId::from("test"),
        ProviderId::from("compatible"),
        "https://example.com",
        "model",
        None,
    );
    let request = ProviderRequest::new(route, vec![message], vec![], None)
        .with_images(vec![(artifact, bytes.into())]);
    let body = super::request_body(&request).unwrap();
    assert_eq!(
        body["messages"][0]["content"][0]["file"]["filename"],
        "document.pdf"
    );
    assert_eq!(
        body["messages"][0]["content"][0]["file"]["file_data"],
        "data:application/pdf;base64,JVBERi1ieXRlcw=="
    );
}

struct FixtureCredentials;
impl CredentialSource for FixtureCredentials {
    fn resolve(&self, _reference: &crate::CredentialRef) -> Result<Secret, AuthError> {
        Ok(Secret::new("fixture-key"))
    }
}

fn sse(chunks: &[Value]) -> String {
    let mut body: String = chunks
        .iter()
        .map(|chunk| format!("data: {chunk}\n\n"))
        .collect();
    body.push_str("data: [DONE]\n\n");
    body
}

/// Serves one canned SSE response and returns the raw request it received.
fn fixture(body: String) -> (String, mpsc::Receiver<String>, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind fixture");
    let endpoint = format!(
        "http://{}/v1",
        listener.local_addr().expect("fixture address")
    );
    let (send, receive) = mpsc::channel();
    let thread = thread::spawn(move || {
        let (mut socket, _) = listener.accept().expect("accept request");
        socket
            .set_read_timeout(Some(Duration::from_secs(3)))
            .expect("set read timeout");
        let mut bytes = Vec::new();
        let mut chunk = [0_u8; 4096];
        loop {
            let count = socket.read(&mut chunk).expect("read request");
            bytes.extend_from_slice(&chunk[..count]);
            let text = String::from_utf8_lossy(&bytes);
            if let Some((head, rest)) = text.split_once("\r\n\r\n") {
                let length = head
                    .lines()
                    .find_map(|line| {
                        line.to_ascii_lowercase()
                            .strip_prefix("content-length:")?
                            .trim()
                            .parse()
                            .ok()
                    })
                    .unwrap_or(0_usize);
                if rest.len() >= length {
                    break;
                }
            }
        }
        send.send(String::from_utf8_lossy(&bytes).into_owned())
            .expect("send captured request");
        write!(
            socket,
            "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
            body.len()
        )
        .expect("write response");
    });
    (endpoint, receive, thread)
}

#[tokio::test]
async fn configured_missing_environment_key_fails_before_request() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let endpoint = format!("http://{}/v1", listener.local_addr().unwrap());
    let variable = format!(
        "HULL_ABSENT_TEST_KEY_{}",
        MessageId::new().as_uuid().simple()
    );
    assert!(std::env::var_os(&variable).is_none());
    let adapter = ChatCompletionsAdapter::new(
        ProviderId::from("local"),
        &endpoint,
        Some(Arc::new(crate::adapters::EnvCredentialSource::named(
            variable,
        ))),
        Duration::from_secs(5),
        Some(Duration::from_secs(5)),
    );
    let outcome = adapter
        .stream(request(&endpoint, true, vec![]), CancellationToken::new())
        .await;
    assert!(outcome.is_err());
    assert!(
        matches!(listener.accept(), Err(error) if error.kind() == std::io::ErrorKind::WouldBlock)
    );
}

fn adapter(endpoint: &str, keyed: bool) -> ChatCompletionsAdapter {
    ChatCompletionsAdapter::new(
        ProviderId::from("local"),
        endpoint,
        keyed.then(|| Arc::new(FixtureCredentials) as Arc<dyn CredentialSource>),
        Duration::from_secs(5),
        Some(Duration::from_secs(5)),
    )
}

fn request(endpoint: &str, keyed: bool, tools: Vec<ToolSchema>) -> ProviderRequest {
    let route = Route::new(
        RouteId::from("route"),
        ProviderId::from("local"),
        endpoint,
        "llama3.2:latest",
        keyed.then(|| crate::CredentialRef::from("local")),
    );
    let message = Message::from_text(Role::User, "hi");
    ProviderRequest::new(
        route,
        vec![
            Message::from_text(Role::HookNote, "hook note must not reach provider"),
            message,
        ],
        tools,
        Some(64),
    )
}

async fn run(
    endpoint: &str,
    keyed: bool,
    tools: Vec<ToolSchema>,
    received: mpsc::Receiver<String>,
    server: thread::JoinHandle<()>,
) -> (Vec<ProviderEvent>, String) {
    let events = adapter(endpoint, keyed)
        .stream(request(endpoint, keyed, tools), CancellationToken::new())
        .await
        .expect("stream opens")
        .collect::<Vec<_>>()
        .await;
    server.join().expect("fixture joins");
    let events = events
        .into_iter()
        .collect::<Result<Vec<_>, _>>()
        .expect("stream succeeds");
    let raw = received.recv().expect("captured request");
    assert!(!raw.contains("hook note must not reach provider"));
    (events, raw)
}

#[tokio::test]
async fn streams_text_and_usage_with_bearer_key() {
    let body = sse(&[
        json!({"choices":[{"delta":{"role":"assistant","content":"hel"}}]}),
        json!({"choices":[{"delta":{"content":"lo"},"finish_reason":"stop"}]}),
        json!({"choices":[],"usage":{"prompt_tokens":7,"completion_tokens":3,"prompt_tokens_details":{"cached_tokens":2}}}),
    ]);
    let (endpoint, received, server) = fixture(body);
    let (events, raw) = run(&endpoint, true, Vec::new(), received, server).await;

    assert!(raw.starts_with("POST /v1/chat/completions "));
    assert!(
        raw.to_ascii_lowercase()
            .contains("authorization: bearer fixture-key")
    );
    let sent: Value =
        serde_json::from_str(raw.split_once("\r\n\r\n").expect("body").1).expect("json");
    assert_eq!(sent["model"], "llama3.2:latest");
    assert_eq!(sent["messages"][0], json!({"role":"user","content":"hi"}));
    assert_eq!(sent["max_tokens"], 64);
    let text: String = events
        .iter()
        .filter_map(|event| match event {
            ProviderEvent::TextDelta(text) => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(text, "hello");
    let Some(ProviderEvent::Usage(usage)) = events
        .iter()
        .find(|event| matches!(event, ProviderEvent::Usage(_)))
    else {
        panic!("usage event missing");
    };
    assert_eq!(
        (
            usage.input,
            usage.output,
            usage.cache_read,
            usage.context_total
        ),
        (5, 3, Some(2), Some(7))
    );
    assert!(matches!(events.last(), Some(ProviderEvent::Completed)));
}

#[tokio::test]
async fn streams_a_tool_call_whose_arguments_arrive_in_fragments() {
    let body = sse(&[
        json!({"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call_1","type":"function","function":{"name":"read_file","arguments":""}}]}}]}),
        json!({"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":"{\"path\":"}}]}}]}),
        json!({"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":"\"a.rs\"}"}}]}}]}),
        json!({"choices":[{"delta":{},"finish_reason":"tool_calls"}]}),
    ]);
    let (endpoint, received, server) = fixture(body);
    let tools = vec![ToolSchema {
        name: "read_file".to_owned(),
        version: 1,
        schema: json!({"type":"object"}),
        schema_hash: ContentHash::sha256(b"read_file"),
    }];
    let (events, raw) = run(&endpoint, false, tools, received, server).await;

    assert!(!raw.to_ascii_lowercase().contains("authorization:"));
    let sent: Value =
        serde_json::from_str(raw.split_once("\r\n\r\n").expect("body").1).expect("json");
    assert_eq!(sent["tools"][0]["function"]["name"], "read_file");
    let complete = events
        .iter()
        .find_map(|event| match event {
            ProviderEvent::ToolCallComplete {
                provider_call_id,
                name,
                arguments,
                ..
            } => Some((
                provider_call_id.as_str().to_owned(),
                name.clone(),
                arguments.clone(),
            )),
            _ => None,
        })
        .expect("tool call completes");
    assert_eq!(
        complete,
        (
            "call_1".to_owned(),
            "read_file".to_owned(),
            json!({"path":"a.rs"})
        )
    );
    assert!(matches!(events.last(), Some(ProviderEvent::Completed)));
}

#[tokio::test]
async fn a_truncated_tool_call_reports_the_stop_reason_without_completing_the_call() {
    for reason in ["length", "content_filter"] {
        let body = sse(&[
            json!({"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call_1","function":{"name":"read_file","arguments":"{"}}]}}]}),
            json!({"choices":[{"delta":{},"finish_reason":reason}]}),
        ]);
        let (endpoint, _received, server) = fixture(body);
        let tool = ToolSchema {
            name: "read_file".to_owned(),
            version: 1,
            schema: json!({"type":"object"}),
            schema_hash: ContentHash::sha256(b"read_file"),
        };
        let events = adapter(&endpoint, false)
            .stream(
                request(&endpoint, false, vec![tool]),
                CancellationToken::new(),
            )
            .await
            .expect("stream opens")
            .collect::<Vec<_>>()
            .await;
        server.join().expect("fixture joins");
        assert!(
            !events
                .iter()
                .any(|event| matches!(event, Ok(ProviderEvent::ToolCallComplete { .. })))
        );
        match reason {
            "length" => assert!(matches!(
                events.last(),
                Some(Err(crate::ProviderError::MaxTokens { .. }))
            )),
            _ => assert!(matches!(events.last(), Some(Ok(ProviderEvent::Incomplete)))),
        }
    }
}

#[test]
fn chat_completions_replay_keeps_the_wire_name_from_the_original_tool_catalog() {
    let (original_wire_name, call, result, tool) =
        crate::adapters::shared::wire_name_replay_fixture();
    assert_ne!(original_wire_name, "a__b");
    let continuation = ProviderRequest::new(
        Route::new(
            RouteId::from("test"),
            ProviderId::from("compatible"),
            "https://example.com",
            "model",
            None,
        ),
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

    let body = super::request_body(&continuation).expect("valid continuation");
    assert_eq!(
        body["messages"][0]["tool_calls"][0]["function"]["name"],
        original_wire_name
    );
    assert_eq!(body["messages"][1]["role"], "tool");
    assert_eq!(body["messages"][1]["tool_call_id"], "call-1");
}

#[test]
fn openrouter_requests_carry_app_attribution_headers_and_others_do_not() {
    let headers = |base_url| {
        let builder = reqwest::Client::new().post("http://localhost/chat/completions");
        super::with_openrouter_attribution(builder, base_url)
            .build()
            .unwrap()
            .headers()
            .clone()
    };
    let openrouter = headers(crate::DEFAULT_OPENROUTER_API_ENDPOINT);
    assert_eq!(
        openrouter["http-referer"],
        "https://github.com/drewling/hull"
    );
    assert_eq!(openrouter["x-openrouter-title"], "Hull");
    let other = headers("https://api.groq.com/openai/v1");
    assert!(other.get("http-referer").is_none() && other.get("x-openrouter-title").is_none());
}

#[tokio::test]
async fn eof_distinguishes_output_and_unfinished_tools() {
    for (chunks, expected) in [
        (vec![], 0),
        (vec![json!({"choices":[{"delta":{"content":"hello"}}]})], 1),
        (
            vec![
                json!({"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call_1","function":{"name":"read_file","arguments":"{"}}]}}]}),
            ],
            2,
        ),
    ] {
        let body = chunks
            .iter()
            .map(|chunk| format!("data: {chunk}\n\n"))
            .collect();
        let (endpoint, _received, server) = fixture(body);
        let events = adapter(&endpoint, false)
            .stream(
                request(
                    &endpoint,
                    false,
                    vec![ToolSchema {
                        name: "read_file".into(),
                        version: 1,
                        schema: json!({"type":"object"}),
                        schema_hash: ContentHash::sha256(b"read_file"),
                    }],
                ),
                CancellationToken::new(),
            )
            .await
            .unwrap()
            .collect::<Vec<_>>()
            .await;
        server.join().unwrap();
        assert!(match expected {
            0 => matches!(
                events.last(),
                Some(Err(ProviderError::StreamEnded {
                    after_activity: false
                }))
            ),
            1 => matches!(
                events.last(),
                Some(Err(ProviderError::StreamEnded {
                    after_activity: true
                }))
            ),
            _ => matches!(
                events.last(),
                Some(Err(ProviderError::StreamEndedDuringToolCall))
            ),
        });
    }
}

#[tokio::test]
async fn eof_after_finish_without_sentinel_succeeds() {
    let body = format!(
        "data: {}\n\n",
        json!({"choices":[{"delta":{"content":"done"},"finish_reason":"stop"}]})
    );
    let (endpoint, _received, server) = fixture(body);
    let events = adapter(&endpoint, false)
        .stream(request(&endpoint, false, vec![]), CancellationToken::new())
        .await
        .unwrap()
        .collect::<Vec<_>>()
        .await;
    server.join().unwrap();
    assert!(matches!(events.last(), Some(Ok(ProviderEvent::Completed))));
}
