use crate::{
    Provider, ProviderError, ProviderEvent, ProviderId, ProviderRequest, Route, RouteId,
    adapters::{
        OpenAiAdapter, Secret,
        tests::http::{FixtureKey, body as sent_body, events, ok, serve, sse, tool},
    },
};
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
    thread,
    time::Duration,
};
use tokio_util::sync::CancellationToken;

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

fn adapter(endpoint: &str) -> OpenAiAdapter {
    OpenAiAdapter::new(ProviderId::from("openai"), endpoint, Arc::new(FixtureKey))
}

/// Answers one request with `stream` and returns the events with what was sent.
async fn exchange(
    stream: &[Value],
    asked: impl FnOnce(String) -> ProviderRequest,
) -> (Vec<Result<ProviderEvent, ProviderError>>, String) {
    let body: String = stream
        .iter()
        .map(|event| sse(std::slice::from_ref(event)))
        .collect();
    let (endpoint, server) = serve(vec![ok(&body)]);
    let events = events(&adapter(&endpoint), asked(endpoint.clone())).await;
    (events, server.join().expect("fixture joins").remove(0))
}

fn hi(endpoint: String) -> ProviderRequest {
    request(endpoint, "openai", vec![text(Role::User, "hi")])
}

#[test]
fn only_explicit_context_length_code_maps_to_context_window_error() {
    for (event, expected) in [
        (
            json!({"response":{"error":{"code":"context_length_exceeded"}}}),
            "ContextWindowExceeded",
        ),
        (
            json!({"error":{"code":"context_length_exceeded"}}),
            "ContextWindowExceeded",
        ),
        (
            json!({"response":{"error":{"code":"invalid_request_error","message":"context length exceeded"}}}),
            "InvalidRequest",
        ),
        (
            json!({"response":{"status":413,"error":{"message":"context length exceeded"}}}),
            "Protocol",
        ),
    ] {
        let error = super::stream::map_api_error(&event);
        assert_eq!(format!("{error:?}"), expected);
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

#[tokio::test]
async fn codex_search_reads_completed_streams_and_rejects_the_rest() {
    let item = |index: u32, item: Value| json!({"type":"response.output_item.done","output_index":index,"item":item});
    let done = json!({"type":"response.completed", "response":{"output":[]}});
    let cited = |url: &str, start: u32, end: u32| json!({"type":"url_citation","url":url,"title":"Page","start_index":start,"end_index":end});
    let (first, second) = ("https://example.com/first", "https://example.com/second");
    // The terminal response is sparse; the completed items before it are kept.
    let sparse = [
        item(
            0,
            json!({"type":"web_search_call","action":{"type":"search","sources":[
            {"type":"url","url":first},{"type":"url","url":second}]}}),
        ),
        item(
            1,
            json!({"type":"message","content":[{"text":"First. Second.",
            "annotations":[cited(first, 0, 5), cited(second, 7, 13)]}]}),
        ),
        done.clone(),
    ];
    let oversized = json!({
        "type": "response.completed",
        "padding": "x".repeat(crate::adapters::shared::MAX_PROVIDER_RESPONSE_BYTES),
        "response": {"output": []}
    });
    for (stream, urls) in [
        (vec![done], Some(vec![])),
        (sparse.to_vec(), Some(vec![first, second])),
        (vec![json!({"type":"response.incomplete"})], None),
        (vec![oversized], None),
    ] {
        let (endpoint, server) = serve(vec![ok(&sse(&stream))]);
        let response = reqwest::get(endpoint).await.expect("fixture response");
        let result = super::codex_search_response(response, CancellationToken::new()).await;
        server.join().expect("fixture finished");
        match urls {
            Some(urls) if !urls.is_empty() => {
                let results = super::parse_openai_native_results(&result.unwrap(), 2).unwrap();
                let found: Vec<_> = results.iter().map(|result| result.url.as_str()).collect();
                assert_eq!(found, urls);
            }
            Some(_) => assert!(result.is_ok()),
            None => assert!(matches!(result, Err(ProviderError::Protocol))),
        }
    }
}

#[tokio::test]
async fn streams_text_usage_and_bearer_auth_from_local_fixture() {
    let (events, sent) = exchange(
        &[
            json!({"type":"response.output_text.delta","delta":"hello"}),
            json!({"type":"response.completed","response":{"usage":{
                "input_tokens":7,
                "output_tokens":3,
                "input_tokens_details":{
                    "cached_tokens":2,
                    "cache_write_tokens":1,
                    "cache_write_tokens_details":{"ttl_30m_tokens":1,"ttl_12h_tokens":0}
                }
            }}}),
        ],
        hi,
    )
    .await;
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
    assert!(sent.contains("POST /v1/responses HTTP/1.1"));
    let headers = sent.to_ascii_lowercase();
    assert!(headers.contains("authorization: bearer fixture-key"));
    assert!(!headers.contains("chatgpt-account-id"));
    assert!(!headers.contains("originator: codex_cli_rs"));
}

#[test]
fn chatgpt_sign_in_rejects_a_binary_file() {
    let bytes = b"original\0bytes".to_vec();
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
    let request =
        request(String::new(), "openai", vec![message]).with_images(vec![(artifact, bytes.into())]);
    assert!(matches!(
        super::request_body(&request, true),
        Err(ProviderError::UnsupportedFile)
    ));
}

#[tokio::test]
async fn openai_sends_readable_tool_names_and_descriptions_and_dispatches_them() {
    let call = json!({"type":"function_call","call_id":"call-dot","name":"project__create_seat"});
    let mut done = call.clone();
    done["arguments"] = "{}".into();
    let schema = ToolSchema {
        schema: json!({"type":"object","description":"Adds a seat.","properties":{}}),
        ..tool("project.create_seat")
    };
    let (events, request) = exchange(
        &[
            json!({"type":"response.output_item.added","output_index":0,"item":call}),
            json!({"type":"response.output_item.done","output_index":0,"item":done}),
            json!({"type":"response.completed","response":{}}),
        ],
        |endpoint| {
            ProviderRequest::new(
                route(endpoint, "openai"),
                vec![text(Role::User, "validate names")],
                vec![schema],
                Some(128),
            )
        },
    )
    .await;
    let tool = &sent_body(&request)["tools"][0];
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
async fn output_limit_incomplete_response_is_a_max_tokens_error() {
    let call = json!({"type":"function_call","call_id":"call-1","name":"lookup"});
    let cut = json!({"type":"function_call","call_id":"call-1","name":"lookup","arguments":"{","status":"incomplete"});
    let (events, _) = exchange(
        &[
            json!({"type":"response.output_item.added","output_index":0,"item":call}),
            json!({"type":"response.output_item.done","output_index":0,"item":cut}),
            json!({"type":"response.incomplete","response":{
                "usage":{"input_tokens":5,"output_tokens":3},
                "incomplete_details":{"reason":"max_output_tokens"}
            }}),
        ],
        |endpoint| {
            ProviderRequest::new(
                route(endpoint, "openai"),
                vec![text(Role::User, "hi")],
                vec![tool("lookup")],
                Some(128),
            )
        },
    )
    .await;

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
    let call = json!({"type":"function_call","call_id":"call-1","name":"lookup","arguments":"{}"});
    let (events, sent) = exchange(
        &[
            json!({"type":"response.output_item.done","output_index":0,"item":reasoning}),
            json!({"type":"response.output_item.added","output_index":1,"item":call}),
            json!({"type":"response.output_item.done","output_index":1,"item":call}),
            json!({"type":"response.completed","response":{}}),
        ],
        |endpoint| {
            ProviderRequest::new(
                route(endpoint, "openai"),
                vec![text(Role::User, "go")],
                vec![tool("lookup")],
                Some(128),
            )
        },
    )
    .await;
    let sent = sent_body(&sent);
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
    let (events, sent) = exchange(
        &[
            json!({"type":"response.reasoning_summary_part.added","summary_index":0}),
            json!({"type":"response.reasoning_summary_text.delta","delta":"Check the parser."}),
            json!({"type":"response.reasoning_summary_part.added","summary_index":1}),
            json!({"type":"response.reasoning_summary_text.delta","delta":"Then the tests."}),
            // Two message items; only the item boundary may add anything.
            json!({"type":"response.output_text.delta","output_index":1,"content_index":0,"delta":"Head so"}),
            json!({"type":"response.output_text.delta","output_index":1,"content_index":0,"delta":"uth.\n"}),
            json!({"type":"response.output_text.delta","output_index":2,"content_index":0,"delta":"The del"}),
            json!({"type":"response.output_text.delta","output_index":2,"content_index":0,"delta":"ayed read."}),
            json!({"type":"response.completed","response":{}}),
        ],
        |endpoint| {
            let mut chosen = route(endpoint, "openai");
            chosen.service_tier = Some("priority".to_owned());
            ProviderRequest::new(chosen, vec![text(Role::User, "hi")], Vec::new(), Some(128))
                .with_effort(Some("high".to_owned()))
        },
    )
    .await;
    let summary: String = events
        .iter()
        .filter_map(|event| match event {
            Ok(ProviderEvent::ReasoningSummaryDelta(delta)) => Some(delta.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(summary, "Check the parser.\n\nThen the tests.");
    let reply: String = events
        .iter()
        .filter_map(|event| match event {
            Ok(ProviderEvent::TextDelta(delta)) => Some(delta.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(reply, "Head south.\n\n\nThe delayed read.");
    let body = sent_body(&sent);
    assert_eq!(body["reasoning"], json!({"effort":"high","summary":"auto"}));
    assert_eq!(body["service_tier"], "priority");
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
    let completed = json!({"type":"response.completed","response":{"usage":{
        "input_tokens": 100, "output_tokens": 3,
        "input_tokens_details": {"cached_tokens": 40}
    }}});
    let (events, _) = exchange(&[completed], hi).await;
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
                    json!({"type":"response.output_text.delta","output_index":0,"delta":"fo"}),
                    json!({"type":"response.output_text.delta","output_index":1,"delta":"und"}),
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
        Arc::new(FixtureKey),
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
        vec![
            text(Role::Assistant, "fo\n\nund"),
            text(Role::User, "again"),
        ],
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

    // Bound the loopback receive window before the handshake. The slow request fits,
    // but the stuck request must back up even on hosts with TCP auto-tuning.
    let listener = tokio::net::TcpSocket::new_v4().unwrap();
    listener.set_recv_buffer_size(512 * 1024).unwrap();
    listener.bind("127.0.0.1:0".parse().unwrap()).unwrap();
    let listener = listener.listen(3).unwrap();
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
                    _ => {
                        let frame = socket.next().await.unwrap().unwrap();
                        assert!(frame.is_text());
                        if connection == 2 {
                            // Only jump the client's clock after the entire request was sent.
                            // Leave pings unread so the client sees no progress or reply.
                            held.send(()).unwrap();
                            replying.recv().unwrap();
                        }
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
        Arc::new(FixtureKey),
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
        Arc::new(FixtureKey),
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
