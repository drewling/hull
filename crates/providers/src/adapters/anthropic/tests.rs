use super::*;
use crate::{CredentialRef, ProviderId, Route, RouteId};
use hull_core::{Message, MessageId};
use std::{
    io::{Read, Write},
    net::TcpListener,
    sync::Arc,
    thread,
};

struct FixtureCredentials;

impl CredentialSource for FixtureCredentials {
    fn resolve(&self, _reference: &CredentialRef) -> Result<super::super::Secret, AuthError> {
        Ok(super::super::Secret::new("fixture-key"))
    }
}

#[tokio::test]
async fn model_discovery_lists_models_from_the_authenticated_anthropic_route() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind fixture");
    let endpoint = format!("http://{}", listener.local_addr().expect("fixture address"));
    let server = thread::spawn(move || {
        let (mut socket, _) = listener.accept().expect("accept request");
        let mut request = [0; 2048];
        let length = socket.read(&mut request).expect("read request");
        let request = String::from_utf8_lossy(&request[..length]).to_ascii_lowercase();
        assert!(request.starts_with("get /v1/models?limit=1000 http/1.1"));
        assert!(request.contains("x-api-key: fixture-key"));
        let body = r#"{"data":[{"id":"claude-offered"}]}"#;
        write!(
            socket,
            "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
            body.len()
        )
        .expect("write response");
        socket.flush().expect("flush response");
    });
    let route = Route::new(
        RouteId::from("anthropic-route"),
        ProviderId::from("anthropic"),
        endpoint.clone(),
        "claude-current",
        Some(CredentialRef::from("fixture")),
    );
    let adapter = AnthropicAdapter::new(
        ProviderId::from("anthropic"),
        endpoint,
        Arc::new(FixtureCredentials),
    );

    let models = adapter
        .list_models(&route, CancellationToken::new())
        .await
        .expect("route discovery succeeds");

    assert_eq!(models, ["claude-offered"]);
    server.join().expect("fixture joins");
}

#[test]
fn unknown_anthropic_model_uses_the_4096_output_fallback() {
    let route = Route::new(
        RouteId::from("anthropic-route"),
        ProviderId::from("anthropic"),
        "https://api.anthropic.com/v1",
        "claude-future-model",
        None,
    );
    let request = ProviderRequest::new(
        route,
        vec![Message::new(
            MessageId::new(),
            Role::User,
            vec![ContentBlock::Text {
                text: "hello".into(),
            }],
        )],
        Vec::new(),
        None,
    );

    let body = super::request_body(&request).expect("build Anthropic request body");

    assert_eq!(body["max_tokens"], 4096);
}
