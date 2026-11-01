use crate::{
    Capability, Provider, ProviderError, ProviderEvent, ProviderId,
    ProviderRequest, Route, RouteCapabilities, RouteId,
    adapters::{AuthError, CredentialSource, OpenAiAdapter, Secret},
};
use futures_util::StreamExt;
use hull_core::{
    AttemptId, ContentBlock, Message, MessageId, Role,
    RunId,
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



fn sse(event: &Value) -> String {
    format!("data: {event}\n\n")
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










