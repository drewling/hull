use super::*;
use crate::adapters::tests::http::{FixtureKey, ok, serve, serve_with};
use crate::{CredentialRef, ProviderId, Route, RouteId};
use hull_core::{Message, MessageId};
use std::{sync::Arc, thread::JoinHandle};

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
    let message = Message::from_text(Role::User, "hi");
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

fn fixture_server(pages: &[(&str, &str)]) -> (String, JoinHandle<Vec<String>>) {
    let replies = pages.iter().map(|(_, body)| ok(body)).collect();
    serve(replies)
}

/// Each request must start with its page's path and carry the key.
fn assert_pages(server: JoinHandle<Vec<String>>, pages: &[(&str, &str)]) {
    for (request, (path, _)) in server.join().expect("fixture joins").iter().zip(pages) {
        let request = request.to_ascii_lowercase();
        assert!(request.starts_with(path), "unexpected request: {request}");
        assert!(request.contains("x-api-key: fixture-key"));
    }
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
        Arc::new(FixtureKey),
    );
    (route, adapter)
}

#[tokio::test]
async fn model_discovery_follows_anthropic_model_list_pages() {
    let pages = [
        (
            "get /v1/models?limit=1000 http/1.1",
            r#"{"data":[{"id":"claude-first","display_name":"Claude First","max_input_tokens":200000,"max_tokens":8000,"capabilities":{"effort":{"supported":true,"high":{"supported":true},"max":{"supported":true},"low":{"supported":false}}}}],"has_more":true,"first_id":"claude-first","last_id":"claude-first"}"#,
        ),
        (
            "get /v1/models?limit=1000&after_id=claude-first http/1.1",
            r#"{"data":[{"id":"other-model","visibility":"hidden"}],"has_more":false,"first_id":"other-model","last_id":"other-model"}"#,
        ),
    ];
    let (endpoint, server) = fixture_server(&pages);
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
    assert_pages(server, &pages);
}

#[tokio::test]
async fn model_discovery_rejects_incomplete_pages_cursor_cycles_and_echoed_credentials() {
    let first = "get /v1/models?limit=1000 http/1.1";
    let more = |id: &str, last: &str| {
        format!(r#"{{"data":[{{"id":"{id}"}}],"has_more":true,"last_id":"{last}"}}"#)
    };
    // One request per listing, except the cycle, which only shows on its second page.
    let repeat = more("claude-first", "claude-first");
    let bodies = [
        r#"{"data":[{"id":"claude-first"}],"has_more":true}"#.to_owned(),
        repeat.clone(),
        repeat,
        r#"{"data":[{}],"has_more":false}"#.to_owned(),
        "not json".to_owned(),
        more("fixture-key", "fixture-key"),
        more("Zml4dHVyZS1rZXk", "Zml4dHVyZS1rZXk"),
        more("model-first", "different-cursor"),
    ];
    let pages: Vec<_> = bodies.iter().map(|body| (first, body.as_str())).collect();
    let (endpoint, server) = fixture_server(&pages);
    let (route, adapter) = fixture_route(&endpoint);
    for listing in 0..7 {
        let result = adapter.list_models(&route, CancellationToken::new()).await;
        assert!(
            matches!(result, Err(ProviderError::Protocol)),
            "listing {listing}"
        );
    }
    assert_eq!(server.join().expect("fixture joins").len(), bodies.len());
}

#[tokio::test]
async fn model_discovery_cancels_without_returning_partial_models() {
    let cancellation = CancellationToken::new();
    let server_cancellation = cancellation.clone();
    let (endpoint, server) = serve_with(1, move |_, _| {
        server_cancellation.cancel();
        ok(r#"{"data":[{"id":"claude-first"}],"has_more":true,"last_id":"claude-first"}"#)
    });
    let (route, adapter) = fixture_route(&endpoint);

    let result = adapter.list_models(&route, cancellation).await;

    assert!(matches!(result, Err(ProviderError::Cancelled)));
    server.join().expect("fixture joins");
}
