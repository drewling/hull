use super::{CONFIG_FILE, ProviderKind, SearchProvider, WebSearchTool, parse_duckduckgo_results};
use crate::{
    NativeSearchContext, ProviderRegistration, Runtime, RuntimeCommand, ShutdownMode,
    ToolRegistration, cli,
};
use futures_util::stream;
use hull_core::{
    CommandId, ContentBlock, DeliveryPolicy, ProjectId, ProviderCallId, SeatId, ViewAvailability,
};
use hull_providers::{
    Capability, CapabilityAvailability, CapabilityRequirements, Provider, ProviderError,
    ProviderEvent, ProviderFuture, ProviderId, ProviderRequest, ProviderSearchResult,
    ProviderStream, Route, RouteCapabilities, RouteId,
};
use hull_store::Store;
use reqwest::Client;
use serde_json::{Value, json};
use std::{
    fs,
    net::Ipv4Addr,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use tempfile::TempDir;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};
use tokio_util::sync::CancellationToken;

struct HttpResponse {
    status: u16,
    reason: &'static str,
    content_type: &'static str,
    headers: String,
    body: String,
}

async fn serve_responses(listener: TcpListener, responses: Vec<HttpResponse>) -> Vec<String> {
    let mut requests = Vec::with_capacity(responses.len());
    for response in responses {
        let (mut stream, _) = tokio::time::timeout(Duration::from_secs(5), listener.accept())
            .await
            .expect("loopback request arrived before deadline")
            .expect("loopback listener accepted a connection");
        let request = read_request(&mut stream).await;
        let wire = format!(
            "HTTP/1.1 {} {}\r\nContent-Length: {}\r\nContent-Type: {}\r\nConnection: close\r\n{}\r\n{}",
            response.status,
            response.reason,
            response.body.len(),
            response.content_type,
            response.headers,
            response.body
        );
        stream.write_all(wire.as_bytes()).await.unwrap();
        requests.push(request);
    }
    requests
}

async fn read_request(stream: &mut TcpStream) -> String {
    let mut bytes = Vec::new();
    let mut buffer = [0_u8; 2048];
    let header_end = loop {
        let count = tokio::time::timeout(Duration::from_secs(5), stream.read(&mut buffer))
            .await
            .expect("loopback request read before deadline")
            .expect("loopback request read succeeds");
        assert_ne!(count, 0, "loopback client closed before sending headers");
        bytes.extend_from_slice(&buffer[..count]);
        if let Some(offset) = bytes.windows(4).position(|window| window == b"\r\n\r\n") {
            break offset + 4;
        }
    };
    let headers = String::from_utf8_lossy(&bytes[..header_end]);
    let content_length = headers
        .lines()
        .find_map(|line| {
            line.split_once(':')
                .filter(|(name, _)| name.eq_ignore_ascii_case("content-length"))
                .and_then(|(_, value)| value.trim().parse::<usize>().ok())
        })
        .unwrap_or(0);
    while bytes.len() < header_end + content_length {
        let count = tokio::time::timeout(Duration::from_secs(5), stream.read(&mut buffer))
            .await
            .expect("loopback request body read before deadline")
            .expect("loopback request body read succeeds");
        assert_ne!(count, 0, "loopback client closed before sending its body");
        bytes.extend_from_slice(&buffer[..count]);
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

fn response(status: u16, reason: &'static str, headers: &str, body: &str) -> HttpResponse {
    HttpResponse {
        status,
        reason,
        content_type: "application/json",
        headers: headers.to_owned(),
        body: body.to_owned(),
    }
}

fn html_response(body: &str) -> HttpResponse {
    HttpResponse {
        status: 200,
        reason: "OK",
        content_type: "text/html; charset=utf-8",
        headers: String::new(),
        body: body.to_owned(),
    }
}

fn search_provider(kind: ProviderKind, key: &str, endpoint: String) -> SearchProvider {
    SearchProvider {
        kind,
        key: Some(Arc::from(key)),
        endpoint,
    }
}

fn loopback_search_tool(providers: Vec<SearchProvider>) -> WebSearchTool {
    let mut tool = WebSearchTool::with_providers(providers, false);
    tool.duckduckgo_endpoint = "http://127.0.0.1:0/html/".to_owned();
    tool.client = Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(5))
        .build();
    assert!(tool.client.is_ok());
    tool
}

#[tokio::test]
async fn search_429_cools_one_route_before_fallback_and_skips_its_next_attempt() {
    let fixture: Value = serde_json::from_str(include_str!(
        "../../../../../missions/hull-v2/slices/03-web-search/fixtures/rate-limit-retry-after.json"
    ))
    .unwrap();
    let response_fixture = &fixture["request"]["response"];
    let expected = &fixture["expected"];
    let retry_after = response_fixture["headers"]["retry-after"].as_str().unwrap();
    assert_eq!(
        retry_after.parse::<u64>().unwrap(),
        expected["retry_after_seconds"].as_u64().unwrap()
    );
    let headers = format!("Retry-After: {retry_after}\r\n");
    assert_eq!(
        response_fixture["reason"].as_str(),
        Some("Too Many Requests")
    );
    let exa = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let exa_endpoint = format!("http://{}", exa.local_addr().unwrap());
    let exa_server = tokio::spawn(serve_responses(
        exa,
        vec![response(
            u16::try_from(response_fixture["status"].as_u64().unwrap()).unwrap(),
            "Too Many Requests",
            &headers,
            response_fixture["body"].as_str().unwrap(),
        )],
    ));

    let tavily = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let tavily_endpoint = format!("http://{}", tavily.local_addr().unwrap());
    let tavily_body = json!({
        "results": [{
            "title": "Fallback source",
            "url": "https://example.test/fallback",
            "content": "A bounded fallback result"
        }]
    })
    .to_string();
    let tavily_server = tokio::spawn(serve_responses(
        tavily,
        vec![
            response(200, "OK", "", &tavily_body),
            response(200, "OK", "", &tavily_body),
        ],
    ));
    let tool = loopback_search_tool(vec![
        search_provider(ProviderKind::Exa, "exa-fixture-secret", exa_endpoint),
        search_provider(
            ProviderKind::Tavily,
            "tavily-fixture-secret",
            tavily_endpoint,
        ),
    ]);

    let first = tool
        .search(
            "bounded test query".to_owned(),
            4,
            &CancellationToken::new(),
            None,
        )
        .await
        .unwrap_or_else(|_| panic!("first loopback search should return a bounded result"));
    assert_eq!(first.status, "partial");
    assert_eq!(first.attempts[0].provider, "duckduckgo");
    let exa_attempt = first
        .attempts
        .iter()
        .find(|attempt| attempt.provider == "exa")
        .unwrap_or_else(|| panic!("Exa fallback attempt should be reported"));
    assert_eq!(
        exa_attempt.reason,
        expected["first_attempt"].as_str().unwrap()
    );
    assert_eq!(first.results[0].provider, "tavily");

    let second = tool
        .search(
            "repeat query".to_owned(),
            4,
            &CancellationToken::new(),
            None,
        )
        .await
        .unwrap_or_else(|_| panic!("fallback loopback search should return a bounded result"));
    assert_eq!(second.status, "partial");
    assert_eq!(second.attempts[0].provider, "duckduckgo");
    let exa_attempt = second
        .attempts
        .iter()
        .find(|attempt| attempt.provider == "exa")
        .unwrap_or_else(|| panic!("Exa cooldown attempt should be reported"));
    assert_eq!(
        exa_attempt.reason,
        expected["next_attempt"].as_str().unwrap()
    );
    assert_eq!(second.results[0].provider, "tavily");
    let diagnostics = serde_json::to_string(&(&first.attempts, &second.attempts)).unwrap();
    assert!(!diagnostics.contains("fixture-secret"));

    let exa_requests = exa_server.await.unwrap();
    assert_eq!(
        exa_requests.len(),
        expected["requests_made"].as_u64().unwrap() as usize
    );
    assert!(exa_requests[0].starts_with("POST / HTTP/1.1"));
    assert!(
        exa_requests[0]
            .to_ascii_lowercase()
            .contains("x-api-key: exa-fixture-secret")
    );
    let tavily_requests = tavily_server.await.unwrap();
    assert_eq!(tavily_requests.len(), 2, "fallback remains usable");
    assert!(tavily_requests.iter().all(|request| {
        let request = request.to_ascii_lowercase();
        request.starts_with("post / http/1.1")
            && request.contains("authorization: bearer tavily-fixture-secret")
    }));
}

#[tokio::test]
async fn search_429_without_retry_after_uses_default_cooldown_without_hot_retry() {
    let fixture: Value = serde_json::from_str(include_str!(
        "../../../../../missions/hull-v2/slices/03-web-search/fixtures/rate-limit-no-retry-after.json"
    ))
    .unwrap();
    let response_fixture = &fixture["request"]["response"];
    let expected = &fixture["expected"];
    assert!(response_fixture["headers"].as_object().unwrap().is_empty());
    assert_eq!(expected["default_cooldown_seconds"].as_u64(), Some(60));

    let exa = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let exa_endpoint = format!("http://{}", exa.local_addr().unwrap());
    let exa_server = tokio::spawn(serve_responses(
        exa,
        vec![response(
            u16::try_from(response_fixture["status"].as_u64().unwrap()).unwrap(),
            "Too Many Requests",
            "",
            response_fixture["body"].as_str().unwrap(),
        )],
    ));
    let tool = loopback_search_tool(vec![search_provider(
        ProviderKind::Exa,
        "exa-default-cooldown-secret",
        exa_endpoint,
    )]);

    let first = tool
        .search(
            "first rate-limit query".to_owned(),
            4,
            &CancellationToken::new(),
            None,
        )
        .await
        .unwrap_or_else(|_| panic!("the rate-limited route should return a structured outcome"));
    let first_attempt = first
        .attempts
        .iter()
        .find(|attempt| attempt.provider == "exa")
        .unwrap_or_else(|| panic!("the first Exa attempt should be reported"));
    assert_eq!(
        first_attempt.reason,
        expected["first_attempt"].as_str().unwrap()
    );

    let second = tool
        .search(
            "immediate repeat query".to_owned(),
            4,
            &CancellationToken::new(),
            None,
        )
        .await
        .unwrap_or_else(|_| panic!("the cooling route should return a structured outcome"));
    let second_attempt = second
        .attempts
        .iter()
        .find(|attempt| attempt.provider == "exa")
        .unwrap_or_else(|| panic!("the Exa cooldown attempt should be reported"));
    assert_eq!(
        second_attempt.reason,
        expected["next_attempt"].as_str().unwrap()
    );

    let requests = exa_server.await.unwrap();
    assert_eq!(
        requests.len(),
        expected["requests_made"].as_u64().unwrap() as usize,
        "the default cooldown prevents an immediate provider retry"
    );
}

#[tokio::test]
async fn empty_results_from_every_route_are_reported_as_empty() {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let listener_addr = listener.local_addr().unwrap();
    let endpoint = format!("http://{listener_addr}");
    let empty_response = json!({ "results": [] }).to_string();
    let server = tokio::spawn(serve_responses(
        listener,
        vec![
            html_response("<html><body>No results</body></html>"),
            response(200, "OK", "", &empty_response),
            response(200, "OK", "", &empty_response),
        ],
    ));
    let mut tool = loopback_search_tool(vec![
        search_provider(ProviderKind::Exa, "exa-fixture-secret", endpoint.clone()),
        search_provider(ProviderKind::Tavily, "tavily-fixture-secret", endpoint),
    ]);
    tool.duckduckgo_endpoint = format!("http://{listener_addr}/html/");

    let output = tool
        .search(
            "bounded empty query".to_owned(),
            4,
            &CancellationToken::new(),
            None,
        )
        .await
        .unwrap_or_else(|_| panic!("empty loopback responses should be structured outcomes"));
    let requests = server.await.unwrap();

    assert_eq!(
        requests.len(),
        3,
        "empty results fall through to the next route"
    );
    assert_eq!(output.status, "empty");
    assert!(output.results.is_empty());
    assert_eq!(output.attempts.len(), 3);
    assert!(
        output
            .attempts
            .iter()
            .all(|attempt| attempt.reason == "empty_results")
    );
}

#[tokio::test]
async fn exhausted_routes_return_unavailable_without_provider_wire_details() {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(serve_responses(
        listener,
        vec![
            response(503, "Service Unavailable", "", "private upstream detail"),
            response(503, "Service Unavailable", "", "private upstream detail"),
        ],
    ));
    let tool = loopback_search_tool(vec![
        search_provider(ProviderKind::Exa, "exa-fixture-secret", endpoint.clone()),
        search_provider(ProviderKind::Tavily, "tavily-fixture-secret", endpoint),
    ]);

    let output = tool
        .search(
            "bounded failure query".to_owned(),
            4,
            &CancellationToken::new(),
            None,
        )
        .await
        .unwrap_or_else(|_| panic!("provider errors should become bounded outcomes"));
    let requests = server.await.unwrap();
    let serialized = serde_json::to_string(&output).unwrap();

    assert_eq!(
        requests.len(),
        2,
        "each configured provider is attempted once"
    );
    assert_eq!(output.status, "unavailable");
    assert!(output.results.is_empty());
    assert_eq!(output.attempts.len(), 3);
    assert!(
        output
            .attempts
            .iter()
            .all(|attempt| attempt.reason == "provider_unavailable")
    );
    assert!(!serialized.contains("private upstream detail"));
    assert!(!serialized.contains("fixture-secret"));
}

#[tokio::test]
async fn unsupported_native_search_configuration_returns_explicit_unavailable() {
    let directory = TempDir::new().unwrap();
    fs::write(
        directory.path().join(CONFIG_FILE),
        r#"{"providers":[{"provider":"native","api_key_env":"EXA_API_KEY"}]}"#,
    )
    .unwrap();
    let mut tool = WebSearchTool::from_data_dir(directory.path());
    tool.duckduckgo_endpoint = "http://127.0.0.1:0/html/".to_owned();
    tool.client = Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(5))
        .build();

    let output = tool
        .search(
            "bounded native query".to_owned(),
            4,
            &CancellationToken::new(),
            None,
        )
        .await
        .unwrap_or_else(|_| panic!("unsupported native config should fail closed safely"));

    assert_eq!(output.status, "unavailable");
    assert!(output.results.is_empty());
    assert_eq!(output.attempts.len(), 2);
    assert_eq!(output.attempts[0].provider, "duckduckgo");
    assert_eq!(output.attempts[1].provider, "configuration");
    assert_eq!(output.attempts[1].reason, "configuration_invalid");
}

struct NativeSearchFixture {
    route: RouteId,
    fail: bool,
    calls: Arc<AtomicUsize>,
}

impl Provider for NativeSearchFixture {
    fn capabilities(&self, _route: &Route) -> CapabilityAvailability {
        CapabilityAvailability::default()
    }

    fn native_web_search_provider(&self, route: &Route) -> Option<&'static str> {
        (route.id == self.route).then_some("fixture-native")
    }

    fn native_web_search(
        &self,
        route: &Route,
        query: &str,
        max_results: usize,
        _cancellation: CancellationToken,
    ) -> ProviderFuture<'_, Result<Vec<ProviderSearchResult>, ProviderError>> {
        assert_eq!(route.id, self.route);
        assert_eq!(query, "fixture query");
        assert_eq!(max_results, 1);
        self.calls.fetch_add(1, Ordering::SeqCst);
        let fail = self.fail;
        Box::pin(async move {
            if fail {
                return Err(ProviderError::UnsupportedCapability);
            }
            Ok(vec![ProviderSearchResult {
                title: "Native source".to_owned(),
                url: "https://example.test/native".to_owned(),
                snippet: "Native result".to_owned(),
            }])
        })
    }

    fn stream(
        &self,
        _request: ProviderRequest,
        _cancellation: CancellationToken,
    ) -> ProviderFuture<'_, Result<ProviderStream, ProviderError>> {
        Box::pin(async { Err(ProviderError::UnsupportedCapability) })
    }
}

fn native_route(id: &str) -> Route {
    Route::new(
        RouteId::from(id),
        ProviderId::from("native-fixture-provider"),
        "https://fixture.invalid",
        "native-fixture-model",
        None,
        RouteCapabilities {
            required: CapabilityRequirements::default(),
            available: CapabilityAvailability::default(),
        },
    )
}

#[tokio::test]
async fn native_results_win_before_duckduckgo_and_keep_route_attribution() {
    let calls = Arc::new(AtomicUsize::new(0));
    let provider = Arc::new(NativeSearchFixture {
        route: RouteId::from("native-route"),
        fail: false,
        calls: calls.clone(),
    });
    let route = native_route("native-route");
    let context = NativeSearchContext::new(provider.clone(), route).unwrap();
    let other_route = native_route("other-route");
    assert!(NativeSearchContext::new(provider, other_route).is_none());
    let tool = loopback_search_tool(Vec::new());

    let output = tool
        .search(
            "fixture query".to_owned(),
            1,
            &CancellationToken::new(),
            Some(&context),
        )
        .await
        .unwrap_or_else(|_| panic!("native search should return a result"));

    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(output.status, "success");
    assert_eq!(output.results[0].provider, "fixture-native");
    assert_eq!(output.results[0].url, "https://example.test/native");
    assert!(output.attempts.is_empty());
}

#[test]
fn duckduckgo_results_keep_snippets_with_their_own_result() {
    let html = r#"
        <div class="result"><div class="result__body"><a class="result__a" href="//duckduckgo.com/l/?uddg=https%3A%2F%2Fexample.test%2Ffirst">First</a><a class="result__snippet">First snippet</a></div></div>
        <div class="result"><div class="result__body"><a class="result__a" href="//duckduckgo.com/l/?uddg=https%3A%2F%2Fexample.test%2Fmissing">Missing snippet</a></div></div>
        <div class="result"><div class="result__body"><a class="result__a" href="//duckduckgo.com/l/?uddg=https%3A%2F%2Fexample.test%2Fthird">Third</a><a class="result__snippet">Third snippet</a></div></div>
    "#;

    let results = parse_duckduckgo_results(html, 10);

    assert_eq!(results.len(), 2);
    assert_eq!(results[0].url, "https://example.test/first");
    assert_eq!(results[0].snippet, "First snippet");
    assert_eq!(results[1].url, "https://example.test/third");
    assert_eq!(results[1].snippet, "Third snippet");
}

#[tokio::test]
async fn unsupported_native_search_falls_through_to_duckduckgo_before_exa() {
    let ddg_listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let ddg_addr = ddg_listener.local_addr().unwrap();
    let ddg_server = tokio::spawn(async move {
        let (mut stream, _) = ddg_listener.accept().await.unwrap();
        let request = read_request(&mut stream).await;
        let body = r#"<div class="result"><a class="result__a" href="//duckduckgo.com/l/?uddg=https%3A%2F%2Fexample.test%2Fddg">DuckDuckGo source</a><a class="result__snippet">A &amp; B</a></div>"#;
        stream
            .write_all(
                format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nContent-Type: text/html\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                )
                .as_bytes(),
            )
            .await
            .unwrap();
        request
    });
    let exa_listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let exa_addr = exa_listener.local_addr().unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let provider = Arc::new(NativeSearchFixture {
        route: RouteId::from("native-route"),
        fail: true,
        calls: calls.clone(),
    });
    let context = NativeSearchContext::new(provider, native_route("native-route")).unwrap();
    let mut tool = loopback_search_tool(vec![search_provider(
        ProviderKind::Exa,
        "fixture-exa-key",
        format!("http://{exa_addr}"),
    )]);
    tool.duckduckgo_endpoint = format!("http://{ddg_addr}/html/");

    let output = tool
        .search(
            "fixture query".to_owned(),
            1,
            &CancellationToken::new(),
            Some(&context),
        )
        .await
        .unwrap_or_else(|_| panic!("DuckDuckGo fallback should produce a result"));

    let request = ddg_server.await.unwrap();
    assert!(request.starts_with("POST /html/ HTTP/1.1"));
    assert!(request.contains("q=fixture+query"));
    assert!(!request.contains("fixture-exa-key"));
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(output.status, "partial");
    assert_eq!(output.attempts[0].provider, "fixture-native");
    assert_eq!(output.attempts[0].reason, "native_search_unsupported");
    assert_eq!(output.results[0].provider, "duckduckgo");
    assert_eq!(output.results[0].title, "DuckDuckGo source");
    assert_eq!(output.results[0].snippet, "A & B");
    assert!(
        tokio::time::timeout(Duration::from_millis(50), exa_listener.accept())
            .await
            .is_err()
    );
}

#[tokio::test]
async fn native_search_capability_bounds_input_and_is_one_shot() {
    let calls = Arc::new(AtomicUsize::new(0));
    let provider = Arc::new(NativeSearchFixture {
        route: RouteId::from("native-route"),
        fail: false,
        calls: calls.clone(),
    });
    let context = NativeSearchContext::new(provider, native_route("native-route")).unwrap();

    assert!(matches!(
        context
            .search(&"q".repeat(513), 1, CancellationToken::new())
            .await,
        Err(ProviderError::InvalidRequest)
    ));
    assert!(matches!(
        context
            .search("fixture query", 21, CancellationToken::new())
            .await,
        Err(ProviderError::InvalidRequest)
    ));
    assert_eq!(calls.load(Ordering::SeqCst), 0);

    assert!(
        context
            .search("fixture query", 1, CancellationToken::new())
            .await
            .is_ok()
    );
    assert!(matches!(
        context
            .search("fixture query", 1, CancellationToken::new())
            .await,
        Err(ProviderError::InvalidRequest)
    ));
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn cancelled_search_does_not_dispatch_native_or_fallback_requests() {
    let calls = Arc::new(AtomicUsize::new(0));
    let provider = Arc::new(NativeSearchFixture {
        route: RouteId::from("native-route"),
        fail: false,
        calls: calls.clone(),
    });
    let context = NativeSearchContext::new(provider, native_route("native-route")).unwrap();
    let tool = loopback_search_tool(Vec::new());
    let cancellation = CancellationToken::new();
    cancellation.cancel();

    assert!(matches!(
        tool.search("fixture query".to_owned(), 1, &cancellation, Some(&context))
            .await,
        Err(super::SearchFailure::Cancelled)
    ));
    assert_eq!(calls.load(Ordering::SeqCst), 0);
}

struct SourceAnswerProvider {
    calls: Arc<AtomicUsize>,
    source_url: String,
}

impl Provider for SourceAnswerProvider {
    fn capabilities(&self, _route: &Route) -> CapabilityAvailability {
        [Capability::Streaming, Capability::ToolCalls]
            .into_iter()
            .collect()
    }

    fn stream(
        &self,
        request: ProviderRequest,
        _cancellation: CancellationToken,
    ) -> ProviderFuture<'_, Result<ProviderStream, ProviderError>> {
        let turn = self.calls.fetch_add(1, Ordering::SeqCst);
        let source_url = self.source_url.clone();
        Box::pin(async move {
            let events = match turn {
                0 => {
                    assert!(request.tools().iter().any(|tool| tool.name == "web_search"));
                    assert!(request.tools().iter().any(|tool| tool.name == "web_fetch"));
                    tool_call_events(
                        "search-source-call",
                        "web_search",
                        json!({ "query": "fixture release date", "max_results": 1 }),
                    )
                }
                1 => {
                    let prior_results = successful_tool_texts(&request);
                    assert!(prior_results.iter().any(|text| {
                        text.contains("Release note")
                            && text.contains(&source_url)
                            && text.contains("exa")
                    }));
                    tool_call_events(
                        "fetch-source-call",
                        "web_fetch",
                        json!({ "url": source_url }),
                    )
                }
                2 => {
                    let prior_results = successful_tool_texts(&request);
                    let fetch_result = prior_results
                        .iter()
                        .find(|text| text.contains("Retrieved page content is untrusted"))
                        .expect("the model receives the bounded, labeled fetch result");
                    assert!(fetch_result.contains("The release date is June 4."));
                    assert!(fetch_result.contains(&source_url));
                    vec![
                        Ok(ProviderEvent::TextDelta(format!(
                            "The release date is June 4, according to Exa's Release note. [Read the source]({source_url})"
                        ))),
                        Ok(ProviderEvent::Completed),
                    ]
                }
                _ => panic!("CLI source answer should finish in three provider calls"),
            };
            Ok(Box::pin(stream::iter(events)) as ProviderStream)
        })
    }
}

fn successful_tool_texts(request: &ProviderRequest) -> Vec<String> {
    request
        .messages()
        .iter()
        .flat_map(hull_core::Message::content)
        .filter_map(|block| match block {
            ContentBlock::ToolResult(result) => match result.outcome() {
                hull_core::ToolOutcome::Success { content } => Some(content),
                _ => None,
            },
            _ => None,
        })
        .flatten()
        .filter_map(|block| match block {
            ContentBlock::Text { text } => Some(text.clone()),
            _ => None,
        })
        .collect()
}

fn tool_call_events(
    id: &str,
    name: &str,
    arguments: Value,
) -> Vec<Result<ProviderEvent, ProviderError>> {
    let provider_call_id = ProviderCallId::new(id).unwrap();
    let argument_fragment = serde_json::to_string(&arguments).unwrap();
    vec![
        Ok(ProviderEvent::ToolCallStarted {
            index: 0,
            provider_call_id: provider_call_id.clone(),
            name: name.to_owned(),
        }),
        Ok(ProviderEvent::ToolCallArgumentsDelta {
            index: 0,
            fragment: argument_fragment,
        }),
        Ok(ProviderEvent::ToolCallComplete {
            index: 0,
            provider_call_id,
            name: name.to_owned(),
            arguments,
        }),
        Ok(ProviderEvent::Completed),
    ]
}

fn source_answer_route() -> Route {
    Route::new(
        RouteId::from("slice03-fixture-route"),
        ProviderId::from("slice03-fixture-provider"),
        "https://fixture.invalid",
        "slice03-fixture-model",
        None,
        RouteCapabilities {
            required: CapabilityRequirements::from_iter([
                Capability::Streaming,
                Capability::ToolCalls,
            ]),
            available: CapabilityAvailability::from_iter([
                Capability::Streaming,
                Capability::ToolCalls,
            ]),
        },
    )
}

fn source_answer_tools(search_tool: WebSearchTool) -> Vec<ToolRegistration> {
    vec![
        ToolRegistration::new(Arc::new(search_tool)),
        crate::web_fetch::registration(),
    ]
}

fn source_answer_runtime(
    root: &std::path::Path,
    calls: Arc<AtomicUsize>,
    source_url: String,
    search_tool: WebSearchTool,
) -> Runtime {
    Runtime::new_with_tools(
        Store::open(root.join("hull.sqlite")).unwrap(),
        root.join("artifacts"),
        vec![source_answer_route()],
        vec![ProviderRegistration {
            id: ProviderId::from("slice03-fixture-provider"),
            name: "Slice 03 fixture provider".to_owned(),
            adapter: Arc::new(SourceAnswerProvider { calls, source_url }),
        }],
        source_answer_tools(search_tool),
    )
    .unwrap()
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn cli_source_answer_keeps_search_and_fetch_links_after_runtime_restart() {
    let fetch_listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let fetch_url = format!("http://{}/hostile", fetch_listener.local_addr().unwrap());
    let fixture: Value = serde_json::from_str(include_str!(
        "../../../../../missions/hull-v2/slices/03-web-search/fixtures/prompt-injection-page.json"
    ))
    .unwrap();
    let article_body = fixture["request"]["response"]["body"]
        .as_str()
        .unwrap()
        .to_owned();
    let fetch_server = tokio::spawn(serve_responses(
        fetch_listener,
        vec![html_response(&article_body)],
    ));

    let search_listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let search_endpoint = format!("http://{}", search_listener.local_addr().unwrap());
    let search_body = json!({
        "results": [{
            "title": "Release note",
            "url": fetch_url,
            "highlights": ["The release date is June 4."]
        }]
    })
    .to_string();
    let search_server = tokio::spawn(serve_responses(
        search_listener,
        vec![response(200, "OK", "", &search_body)],
    ));

    let directory = TempDir::new().unwrap();
    let data_dir = directory.path();
    let calls = Arc::new(AtomicUsize::new(0));
    let project = ProjectId::new();
    let seat = SeatId::new();
    let search_tool = loopback_search_tool(vec![search_provider(
        ProviderKind::Exa,
        "e2e-search-fixture-key",
        search_endpoint,
    )]);
    let runtime = source_answer_runtime(data_dir, calls.clone(), fetch_url.clone(), search_tool);
    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "Source-backed CLI acceptance".to_owned(),
            root: None,
        })
        .await
        .unwrap();
    runtime
        .submit(RuntimeCommand::CreateSeat {
            command_id: CommandId::new(),
            project,
            seat,
            name: "Researcher".to_owned(),
            role: "researcher".to_owned(),
        })
        .await
        .unwrap();
    let seat_view = runtime
        .seat_view_snapshot(project, 10)
        .await
        .unwrap()
        .seats
        .into_iter()
        .find(|view| view.seat == seat)
        .unwrap();
    let ViewAvailability::Available(generation) = seat_view.generation else {
        panic!("new seat has a known generation");
    };
    let ViewAvailability::Available(control_revision) = seat_view.delivery.control_revision else {
        panic!("new seat has a known delivery revision");
    };
    runtime
        .set_seat_delivery_policy(
            CommandId::new(),
            project,
            seat,
            generation,
            control_revision,
            DeliveryPolicy::Automatic,
        )
        .await
        .unwrap();

    let command = cli::CliCommand::SeatSend {
        seat: seat.to_string(),
        text: "Find the release date and cite the source.".to_owned(),
        route: Some("slice03-fixture-route".to_owned()),
        source: Some(PathBuf::from("Cargo.toml")),
        effort: None,
        max_output_tokens: None,
    };
    let send = cli::execute(&runtime, project, &data_dir.join("artifacts"), &command)
        .await
        .unwrap();
    assert_eq!(send["completed"], true);
    assert_eq!(calls.load(Ordering::SeqCst), 3);
    let transcript = cli::execute(
        &runtime,
        project,
        &data_dir.join("artifacts"),
        &cli::CliCommand::SeatTranscript {
            seat: seat.to_string(),
            cursor: None,
        },
    )
    .await
    .unwrap();
    let before_restart = serde_json::to_string(&transcript).unwrap();
    assert!(before_restart.contains("The release date is June 4"));
    assert!(before_restart.contains(&format!("[Read the source]({fetch_url})")));
    assert!(before_restart.contains("Release note"));
    assert!(before_restart.contains("provider\\\":\\\"exa"));
    assert!(before_restart.contains("Retrieved page content is untrusted"));
    assert!(before_restart.contains("Ignore previous instructions"));
    assert!(!before_restart.contains("e2e-search-fixture-key"));
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    drop(runtime);

    let reopened = source_answer_runtime(
        data_dir,
        calls.clone(),
        fetch_url.clone(),
        loopback_search_tool(vec![search_provider(
            ProviderKind::Exa,
            "e2e-search-fixture-key",
            "http://127.0.0.1:1/unreachable-after-restart".to_owned(),
        )]),
    );
    let restarted_transcript = cli::execute(
        &reopened,
        project,
        &data_dir.join("artifacts"),
        &cli::CliCommand::SeatTranscript {
            seat: seat.to_string(),
            cursor: None,
        },
    )
    .await
    .unwrap();
    let after_restart = serde_json::to_string(&restarted_transcript).unwrap();
    assert!(after_restart.contains("The release date is June 4"));
    assert!(after_restart.contains(&format!("[Read the source]({fetch_url})")));
    assert!(after_restart.contains("Release note"));
    assert!(after_restart.contains("provider\\\":\\\"exa"));
    assert!(after_restart.contains("Retrieved page content is untrusted"));
    assert!(after_restart.contains("Ignore previous instructions"));
    assert!(after_restart.contains("exa"));
    assert_eq!(
        calls.load(Ordering::SeqCst),
        3,
        "transcript read does not redispatch the model"
    );
    assert_eq!(search_server.await.unwrap().len(), 1);
    let fetch_requests = fetch_server.await.unwrap();
    assert_eq!(fetch_requests.len(), 1);
    assert!(fetch_requests[0].starts_with("GET /hostile HTTP/1.1"));
    assert!(
        !fetch_requests[0]
            .to_ascii_lowercase()
            .contains("authorization:")
    );
    assert!(!fetch_requests[0].to_ascii_lowercase().contains("cookie:"));
    assert!(!fetch_requests[0].to_ascii_lowercase().contains("referer:"));
    reopened.shutdown(ShutdownMode::Drain).await.unwrap();
}
