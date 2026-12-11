use super::*;
use crate::{CredentialRef, ProviderId, Route, RouteId};
use hull_core::{Message, MessageId};
use std::{
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    sync::Arc,
    thread::{self, JoinHandle},
};

#[test]
fn a_tool_without_a_description_is_sent_with_an_empty_one() {
    let route = Route::new(
        RouteId::from("test"),
        ProviderId::from("anthropic"),
        "https://example.com",
        "model",
        None,
    );
    let tool = hull_core::ToolSchema {
        name: "mcp__plain".to_owned(),
        version: 1,
        schema: serde_json::json!({"type":"object","properties":{}}),
        schema_hash: hull_core::ContentHash::sha256(b"mcp__plain"),
    };
    let message = Message::new(
        MessageId::new(),
        Role::User,
        vec![ContentBlock::Text { text: "hi".into() }],
    );
    let body = super::request_body(&ProviderRequest::new(
        route,
        vec![message],
        vec![tool],
        None,
    ))
    .unwrap();
    // Anthropic rejects the whole request when a description is null (#6788).
    assert_eq!(body["tools"][0]["description"], "");
}

#[test]
fn user_image_is_sent_with_native_base64_source() {
    let bytes = b"image bytes".to_vec();
    let artifact = hull_core::ArtifactRef {
        path: hull_core::ProjectRelativePath::new("images/test.jpg").unwrap(),
        content_hash: hull_core::ContentHash::sha256(&bytes),
        media_type: Some("image/jpeg".into()),
    };
    let message = Message::new(
        MessageId::new(),
        Role::User,
        vec![ContentBlock::Image {
            artifact: artifact.clone(),
        }],
    );
    let route = Route::new(
        RouteId::from("test"),
        ProviderId::from("anthropic"),
        "https://example.com",
        "model",
        None,
    );
    let request = ProviderRequest::new(route, vec![message], vec![], None)
        .with_images(vec![(artifact, bytes.into())]);
    let body = super::request_body(&request).unwrap();
    assert_eq!(
        body["messages"][0]["content"][0]["source"]["media_type"],
        "image/jpeg"
    );
    assert_eq!(
        body["messages"][0]["content"][0]["source"]["data"],
        "aW1hZ2UgYnl0ZXM="
    );
}

#[test]
fn anthropic_replay_keeps_the_wire_name_from_the_original_tool_catalog() {
    let (original_wire_name, call, result, tool) =
        crate::adapters::shared::wire_name_replay_fixture();
    assert_ne!(original_wire_name, "a__b");
    let continuation = ProviderRequest::new(
        Route::new(
            RouteId::from("test"),
            ProviderId::from("anthropic"),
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
        body["messages"][0]["content"][0]["name"],
        original_wire_name
    );
    assert_eq!(body["messages"][1]["content"][0]["tool_use_id"], "call-1");
}

#[test]
fn files_use_pdf_document_only_when_bytes_are_pdf() {
    let make_request = |bytes: &[u8]| {
        let artifact = hull_core::ArtifactRef {
            path: hull_core::ProjectRelativePath::new("attachments/file").unwrap(),
            content_hash: hull_core::ContentHash::sha256(bytes),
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
            ProviderId::from("anthropic"),
            "https://example.com",
            "model",
            None,
        );
        ProviderRequest::new(route, vec![message], vec![], None)
            .with_images(vec![(artifact, bytes.to_vec().into())])
    };
    let body = super::request_body(&make_request(b"%PDF-bytes")).unwrap();
    assert_eq!(body["messages"][0]["content"][0]["title"], "document.pdf");
    assert_eq!(
        body["messages"][0]["content"][0]["source"]["media_type"],
        "application/pdf"
    );
    assert_eq!(
        body["messages"][0]["content"][0]["source"]["data"],
        "JVBERi1ieXRlcw=="
    );
    let body = super::request_body(&make_request(b"plain notes")).unwrap();
    assert_eq!(body["messages"][0]["content"][0]["type"], "text");
    assert_eq!(
        body["messages"][0]["content"][0]["text"],
        "Attached file document.pdf:\nplain notes"
    );
    assert!(matches!(
        super::request_body(&make_request(&[0xff, 0xfe])),
        Err(ProviderError::UnsupportedFile)
    ));
}

struct FixtureCredentials;

impl CredentialSource for FixtureCredentials {
    fn resolve(&self, _reference: &CredentialRef) -> Result<super::super::Secret, AuthError> {
        Ok(super::super::Secret::new("fixture-key"))
    }
}

fn fixture_server(
    pages: Vec<(&'static str, &'static str)>,
    expected_headers: &'static [&'static str],
) -> (String, JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind fixture");
    let endpoint = format!("http://{}", listener.local_addr().expect("fixture address"));
    let server = thread::spawn(move || {
        for (expected_path, body) in pages {
            let (mut socket, _) = listener.accept().expect("accept request");
            let request = read_fixture_request(&mut socket);
            assert!(
                request.starts_with(expected_path),
                "unexpected request: {request}"
            );
            for header in expected_headers {
                assert!(
                    request.contains(header),
                    "missing header {header}: {request}"
                );
            }
            write_fixture_response(&mut socket, body);
        }
    });
    (endpoint, server)
}

fn read_fixture_request(socket: &mut TcpStream) -> String {
    let mut request = [0; 2048];
    let length = socket.read(&mut request).expect("read request");
    String::from_utf8_lossy(&request[..length]).to_ascii_lowercase()
}

fn write_fixture_response(socket: &mut TcpStream, body: &str) {
    write!(
        socket,
        "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
        body.len()
    )
    .expect("write response");
    socket.flush().expect("flush response");
}

fn fixture_route(endpoint: &str) -> (Route, AnthropicAdapter) {
    let route = Route::new(
        RouteId::from("anthropic-route"),
        ProviderId::from("anthropic"),
        endpoint.to_owned(),
        "claude-current",
        Some(CredentialRef::from("fixture")),
    );
    let adapter = AnthropicAdapter::new(
        ProviderId::from("anthropic"),
        endpoint,
        Arc::new(FixtureCredentials),
    );
    (route, adapter)
}

#[tokio::test]
async fn model_discovery_follows_anthropic_model_list_pages() {
    let (endpoint, server) = fixture_server(
        vec![
            (
                "get /v1/models?limit=1000 http/1.1",
                r#"{"data":[{"id":"claude-first","display_name":"Claude First","max_input_tokens":200000,"max_tokens":8000,"capabilities":{"effort":{"supported":true,"high":{"supported":true},"max":{"supported":true},"low":{"supported":false}}}}],"has_more":true,"first_id":"claude-first","last_id":"claude-first"}"#,
            ),
            (
                "get /v1/models?limit=1000&after_id=claude-first http/1.1",
                r#"{"data":[{"id":"other-model","visibility":"hidden"}],"has_more":false,"first_id":"other-model","last_id":"other-model"}"#,
            ),
        ],
        &["x-api-key: fixture-key"],
    );
    let (route, adapter) = fixture_route(&endpoint);

    let models = adapter
        .list_models(&route, CancellationToken::new())
        .await
        .expect("all pages are discovered");

    assert_eq!(
        models
            .models
            .iter()
            .map(|model| model.id.as_str())
            .collect::<Vec<_>>(),
        ["claude-first", "other-model"]
    );
    let first = models.models.first().unwrap();
    assert_eq!(first.display_name.as_deref(), Some("Claude First"));
    assert_eq!(first.context_window_tokens, Some(200000));
    assert_eq!(first.max_output_tokens, Some(8000));
    assert_eq!(first.supported_efforts, ["high", "max"]);
    assert!(models.models[1].supported_efforts.is_empty());
    assert_eq!(models.completeness, crate::ModelListCompleteness::Complete);
    server.join().expect("fixture joins");
}

#[tokio::test]
async fn model_discovery_rejects_incomplete_pages_and_cursor_cycles() {
    let (endpoint, server) = fixture_server(
        vec![
            (
                "get /v1/models?limit=1000 http/1.1",
                r#"{"data":[{"id":"claude-first"}],"has_more":true}"#,
            ),
            (
                "get /v1/models?limit=1000 http/1.1",
                r#"{"data":[{"id":"claude-first"}],"has_more":true,"last_id":"claude-first"}"#,
            ),
            (
                "get /v1/models?limit=1000&after_id=claude-first http/1.1",
                r#"{"data":[{"id":"claude-first"}],"has_more":true,"last_id":"claude-first"}"#,
            ),
            (
                "get /v1/models?limit=1000 http/1.1",
                r#"{"data":[{}],"has_more":false}"#,
            ),
            ("get /v1/models?limit=1000 http/1.1", "not json"),
        ],
        &["x-api-key: fixture-key"],
    );
    let (route, adapter) = fixture_route(&endpoint);

    let missing = adapter.list_models(&route, CancellationToken::new()).await;
    assert!(matches!(missing, Err(ProviderError::Protocol)));
    let repeated = adapter.list_models(&route, CancellationToken::new()).await;
    assert!(matches!(repeated, Err(ProviderError::Protocol)));
    let malformed = adapter.list_models(&route, CancellationToken::new()).await;
    assert!(matches!(malformed, Err(ProviderError::Protocol)));
    let unreadable = adapter.list_models(&route, CancellationToken::new()).await;
    assert!(matches!(unreadable, Err(ProviderError::Protocol)));
    server.join().expect("fixture joins");
}

#[tokio::test]
async fn model_discovery_never_uses_echoed_credentials_as_cursor() {
    let (endpoint, server) = fixture_server(
        vec![
            (
                "get /v1/models?limit=1000 http/1.1",
                r#"{"data":[{"id":"fixture-key"}],"has_more":true,"last_id":"fixture-key"}"#,
            ),
            (
                "get /v1/models?limit=1000 http/1.1",
                r#"{"data":[{"id":"Zml4dHVyZS1rZXk"}],"has_more":true,"last_id":"Zml4dHVyZS1rZXk"}"#,
            ),
            (
                "get /v1/models?limit=1000 http/1.1",
                r#"{"data":[{"id":"model-first"}],"has_more":true,"last_id":"different-cursor"}"#,
            ),
        ],
        &["x-api-key: fixture-key"],
    );
    let (route, adapter) = fixture_route(&endpoint);
    for _ in 0..3 {
        assert!(matches!(
            adapter.list_models(&route, CancellationToken::new()).await,
            Err(ProviderError::Protocol)
        ));
    }
    server.join().unwrap();
}

#[tokio::test]
async fn model_discovery_cancels_without_returning_partial_models() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind fixture");
    let endpoint = format!("http://{}", listener.local_addr().expect("fixture address"));
    let cancellation = CancellationToken::new();
    let server_cancellation = cancellation.clone();
    let server = thread::spawn(move || {
        let (mut socket, _) = listener.accept().expect("accept request");
        let request = read_fixture_request(&mut socket);
        assert!(request.starts_with("get /v1/models?limit=1000 http/1.1"));
        assert!(request.contains("x-api-key: fixture-key"));
        write_fixture_response(
            &mut socket,
            r#"{"data":[{"id":"claude-first"}],"has_more":true,"last_id":"claude-first"}"#,
        );
        server_cancellation.cancel();
    });
    let (route, adapter) = fixture_route(&endpoint);

    let result = adapter.list_models(&route, cancellation).await;

    assert!(matches!(result, Err(ProviderError::Cancelled)));
    server.join().expect("fixture joins");
}

#[tokio::test]
async fn oauth_model_page_preserves_beta_query_and_authorization() {
    let (endpoint, server) = fixture_server(
        vec![(
            "get /v1/models?beta=true&limit=1000&after_id=cursor-one http/1.1",
            r#"{"data":[{"id":"claude-subscription"}],"has_more":false}"#,
        )],
        &[
            "authorization: bearer fixture-token",
            "anthropic-beta: oauth-2025-04-20",
        ],
    );
    let adapter = AnthropicAdapter::new(
        ProviderId::from("anthropic"),
        endpoint,
        Arc::new(FixtureCredentials),
    );
    let mut budget = super::super::model_list::MAX_CATALOG_BYTES;
    let page = super::model_list::request_models_page(
        &adapter,
        &super::super::Secret::new("fixture-token"),
        true,
        (Some("cursor-one"), &mut budget),
        &CancellationToken::new(),
    )
    .await
    .expect("subscription page is discovered");

    assert_eq!(
        page.models
            .iter()
            .map(|model| model.id.as_str())
            .collect::<Vec<_>>(),
        ["claude-subscription"]
    );
    assert_eq!(page.next_cursor, None);
    server.join().expect("fixture joins");
}
