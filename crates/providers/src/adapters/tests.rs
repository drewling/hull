mod request_errors;
mod streaming;
mod upload;

use super::{AnthropicAdapter, AuthError, CredentialSource, Secret};
use crate::{Provider, ProviderError, ProviderEvent, ProviderId, ProviderRequest, Route, RouteId};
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
fn anthropic_request_output_limit_uses_a_listed_model_limit() {
    let adapter = AnthropicAdapter::new(
        ProviderId::from("anthropic"),
        "https://api.anthropic.com",
        Arc::new(FixtureCredentials),
    );

    assert_eq!(
        adapter.request_output_limit(None, Some(128_000)),
        Some(128_000)
    );
    assert_eq!(
        adapter.request_output_limit(Some(8_000), Some(128_000)),
        Some(8_000)
    );
    assert_eq!(adapter.request_output_limit(None, None), None);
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
            .map_or_default(|value| format!("Retry-After: {value}\r\n"));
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
async fn tool_results_reuse_the_native_anthropic_tool_use_id() {
    let call_id = ToolCallId::new();
    let call = ToolCall::new(call_id, "lookup", json!({"q":"x"}))
        .expect("valid tool call")
        .with_provider_call_id(ProviderCallId::new("toolu_kept").expect("nonempty provider ID"));
    let result = ToolResult::new(
        call_id,
        ToolOutcome::Success {
            content: vec![ContentBlock::Text {
                text: "found".to_owned(),
            }],
        },
    );
    let input = request(
        "http://127.0.0.1:1".to_owned(),
        vec![
            text_message(Role::HookNote, "must not be sent to the provider"),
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
    assert!(
        !body
            .to_string()
            .contains("must not be sent to the provider")
    );
    assert_eq!(body["messages"][0]["content"][0]["id"], "toolu_kept");
    assert_eq!(
        body["messages"][1]["content"][0]["tool_use_id"],
        "toolu_kept"
    );
}

#[test]
fn tool_result_screenshots_reach_the_model() {
    let call_id = ToolCallId::new();
    let call = ToolCall::new(call_id, "screenshot", json!({}))
        .expect("valid tool call")
        .with_provider_call_id(ProviderCallId::new("call_1").expect("nonempty provider ID"));
    let second_call_id = ToolCallId::new();
    let second_call = ToolCall::new(second_call_id, "read", json!({}))
        .expect("valid tool call")
        .with_provider_call_id(ProviderCallId::new("call_2").expect("nonempty provider ID"));
    let bytes = b"image bytes".to_vec();
    let artifact = hull_core::ArtifactRef {
        path: hull_core::ProjectRelativePath::new("images/shot.png").unwrap(),
        content_hash: ContentHash::sha256(&bytes),
        media_type: Some("image/png".into()),
    };
    let result = ToolResult::new(
        call_id,
        ToolOutcome::Success {
            content: vec![
                ContentBlock::Text {
                    text: "captured".to_owned(),
                },
                ContentBlock::Image {
                    artifact: artifact.clone(),
                },
            ],
        },
    );
    let second_result = ToolResult::new(
        second_call_id,
        ToolOutcome::Success {
            content: vec![ContentBlock::Text {
                text: "read".to_owned(),
            }],
        },
    );
    let input = request(
        "http://127.0.0.1:1".to_owned(),
        vec![
            Message::new(
                MessageId::new(),
                Role::Assistant,
                vec![
                    ContentBlock::ToolCall(call),
                    ContentBlock::ToolCall(second_call),
                ],
            ),
            Message::new(
                MessageId::new(),
                Role::Tool,
                vec![ContentBlock::ToolResult(result)],
            ),
            Message::new(
                MessageId::new(),
                Role::Tool,
                vec![ContentBlock::ToolResult(second_result)],
            ),
        ],
        Vec::new(),
    )
    .with_images(vec![(artifact, bytes.into())]);

    let anthropic = super::anthropic::request_body(&input).unwrap();
    let output = &anthropic["messages"][1]["content"][0]["content"];
    assert_eq!(output[0]["text"], "captured");
    assert_eq!(output[1]["source"]["data"], "aW1hZ2UgYnl0ZXM=");

    let chat = super::chat_completions::request_body(&input).unwrap();
    assert_eq!(chat["messages"][1]["role"], "tool");
    assert_eq!(chat["messages"][1]["content"], "captured");
    assert_eq!(chat["messages"][2]["role"], "tool");
    assert_eq!(chat["messages"][2]["content"], "read");
    assert_eq!(chat["messages"][3]["role"], "user");
    assert_eq!(
        chat["messages"][3]["content"][0]["image_url"]["url"],
        "data:image/png;base64,aW1hZ2UgYnl0ZXM="
    );
}

#[test]
fn anthropic_pins_the_stable_prefix_within_the_breakpoint_limit() {
    let tool = |name: &str| ToolSchema {
        name: name.to_owned(),
        version: 1,
        schema: json!({"type":"object"}),
        schema_hash: ContentHash::sha256(name.as_bytes()),
    };
    let input = request(
        "http://localhost".to_owned(),
        vec![
            text_message(Role::System, "first"),
            text_message(Role::System, "last"),
            text_message(Role::User, "hi"),
        ],
        vec![tool("alpha"), tool("beta")],
    );

    let body = super::anthropic::request_body(&input).unwrap();
    let pinned = json!({"type": "ephemeral", "ttl": "1h"});
    assert_eq!(body["cache_control"], json!({"type": "ephemeral"}));
    assert!(body["system"][0].get("cache_control").is_none());
    assert_eq!(body["system"][1]["cache_control"], pinned);
    assert!(body["tools"][0].get("cache_control").is_none());
    assert_eq!(body["tools"][1]["cache_control"], pinned);
    assert!(body.to_string().matches("cache_control").count() <= 4);
}

#[test]
fn routes_limit_images_as_their_provider_does() {
    let base = "http://127.0.0.1:1";
    let anthropic = AnthropicAdapter::new(
        ProviderId::from("anthropic"),
        base,
        Arc::new(FixtureCredentials),
    );
    let openrouter = super::ChatCompletionsAdapter::new(
        ProviderId::from("openrouter-main"),
        "https://openrouter.ai/api/v1",
        None,
        Duration::from_secs(1),
        None,
    );
    let budgeted = |adapter: &dyn Provider, model: &str, images| {
        let mut route = route(base.to_owned());
        route.model = model.to_owned();
        let limits = adapter.image_limits(&route, images);
        limits.map(|limits| limits.attachment_budget.is_some())
    };
    assert_eq!(budgeted(&anthropic, "claude-opus-5-5", 21), Some(true));
    assert_eq!(
        budgeted(&openrouter, "anthropic/claude-opus-5.5", 21),
        Some(true)
    );
    assert_eq!(budgeted(&openrouter, "openai/gpt-5.5", 21), Some(false));
    // A model from another maker, or a local one with no maker, gets a smaller copy too,
    // unless the endpoint is not known to read it.
    assert_eq!(budgeted(&openrouter, "google/gemini", 21), Some(false));
    assert_eq!(budgeted(&openrouter, "llava:13b", 21), Some(false));
    let custom = super::ChatCompletionsAdapter::new(
        ProviderId::from("ollama"),
        base,
        None,
        Duration::from_secs(1),
        None,
    );
    assert_eq!(budgeted(&custom, "llava:13b", 21), None);

    // One more image leaves earlier ones as they were sent, so the provider's cache still matches.
    let limits = |images| {
        anthropic
            .image_limits(&route(base.to_owned()), images)
            .unwrap()
    };
    assert_eq!(limits(33), limits(64));
    for images in 1..200 {
        assert!(limits(images).max_bytes * images <= limits(images).attachment_budget.unwrap());
    }
}

#[tokio::test]
async fn a_stuck_upload_is_sent_again_on_a_new_connection() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let url = format!("http://{}", listener.local_addr().expect("address"));
    let length = 16 * 1024 * 1024;
    let server = std::thread::spawn(move || {
        let mut chunk = vec![0; 64 * 1024];
        // Reads the start of the first request, then nothing more.
        let (mut stuck, _) = listener.accept().expect("first connection");
        let _ = stuck.read(&mut chunk).expect("read");
        let (mut socket, _) = listener.accept().expect("second connection");
        let (mut request, mut read) = (Vec::new(), 0);
        while read < length {
            let count = socket.read(&mut chunk).expect("read");
            assert!(count > 0, "upload ended early");
            request.extend_from_slice(&chunk[..count]);
            if let Some(end) = request.windows(4).position(|bytes| bytes == b"\r\n\r\n") {
                read = request.len() - end - 4;
            }
        }
        write!(socket, "HTTP/1.1 200 OK\r\ncontent-length: 0\r\n\r\n").expect("reply");
    });
    let client = || super::provider_client(Duration::from_secs(5), None, None);

    let response = super::shared::send_upload(
        client().expect("client").post(url),
        vec![b'x'; length],
        client,
        &CancellationToken::new(),
    )
    .await
    .expect("the second send succeeds");

    assert!(response.status().is_success());
    server.join().expect("server");
}
