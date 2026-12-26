use super::ChatCompletionsAdapter;
use crate::{
    Provider, ProviderEvent, ProviderId, ProviderRequest, Route, RouteId,
    adapters::{
        CredentialSource,
        tests::http::{FixtureKey, body as sent_body, events, ok, serve, sse, tool},
    },
};
use hull_core::{Message, MessageId, Role, ToolSchema};
use serde_json::{Value, json};
use std::{net::TcpListener, sync::Arc, time::Duration};
use tokio_util::sync::CancellationToken;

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
        keyed.then(|| Arc::new(FixtureKey) as Arc<dyn CredentialSource>),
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

/// Answers one request with `chunks` and returns the events with what was sent.
async fn run(
    chunks: &[Value],
    keyed: bool,
    tools: Vec<ToolSchema>,
) -> (Vec<Result<ProviderEvent, crate::ProviderError>>, String) {
    let body = sse(chunks) + "data: [DONE]\n\n";
    let (endpoint, server) = serve(vec![ok(&body)]);
    let endpoint = format!("{endpoint}/v1");
    let events = events(&adapter(&endpoint, keyed), request(&endpoint, keyed, tools)).await;
    let raw = server.join().expect("fixture joins").remove(0);
    assert!(!raw.contains("hook note must not reach provider"));
    (events, raw)
}

#[tokio::test]
async fn streams_text_and_usage_with_bearer_key() {
    let chunks = [
        json!({"choices":[{"delta":{"role":"assistant","content":"hel"}}]}),
        json!({"choices":[{"delta":{"content":"lo"},"finish_reason":"stop"}]}),
        json!({"choices":[],"usage":{"prompt_tokens":7,"completion_tokens":3,"prompt_tokens_details":{"cached_tokens":2}}}),
    ];
    let (events, raw) = run(&chunks, true, Vec::new()).await;
    let events: Vec<_> = events.into_iter().map(Result::unwrap).collect();

    assert!(raw.starts_with("POST /v1/chat/completions "));
    assert!(
        raw.to_ascii_lowercase()
            .contains("authorization: bearer fixture-key")
    );
    let sent = sent_body(&raw);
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
    let chunks = [
        json!({"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call_1","type":"function","function":{"name":"read_file","arguments":""}}]}}]}),
        json!({"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":"{\"path\":"}}]}}]}),
        json!({"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":"\"a.rs\"}"}}]}}]}),
        json!({"choices":[{"delta":{},"finish_reason":"tool_calls"}]}),
    ];
    let (events, raw) = run(&chunks, false, vec![tool("read_file")]).await;
    let events: Vec<_> = events.into_iter().map(Result::unwrap).collect();

    assert!(!raw.to_ascii_lowercase().contains("authorization:"));
    let sent = sent_body(&raw);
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
        let chunks = [
            json!({"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call_1","function":{"name":"read_file","arguments":"{"}}]}}]}),
            json!({"choices":[{"delta":{},"finish_reason":reason}]}),
        ];
        let (events, _) = run(&chunks, false, vec![tool("read_file")]).await;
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
