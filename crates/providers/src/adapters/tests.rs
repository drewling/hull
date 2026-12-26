pub(super) mod http;
mod request_errors;
mod streaming;
mod upload;
mod wire;

use super::AnthropicAdapter;
use crate::{Provider, ProviderError, ProviderEvent, ProviderId, ProviderRequest, Route, RouteId};
use futures_util::StreamExt;
use hull_core::{
    ContentBlock, ContentHash, Message, MessageId, ProviderCallId, Role, ToolCall, ToolCallId,
    ToolOutcome, ToolResult, ToolSchema,
};
use serde_json::{Value, json};
use std::{
    io::{Read, Write},
    net::TcpListener,
    sync::Arc,
    time::Duration,
};
use tokio_util::sync::CancellationToken;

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

fn text_message(role: Role, text: &str) -> Message {
    Message::new(
        MessageId::new(),
        role,
        vec![ContentBlock::Text {
            text: text.to_owned(),
        }],
    )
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
        Arc::new(http::FixtureKey),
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
