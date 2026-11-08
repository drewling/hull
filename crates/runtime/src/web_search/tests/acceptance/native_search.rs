use super::*;

struct NativeSearchFixture {
    route: RouteId,
    fail: bool,
    include_invalid_result: bool,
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
        let include_invalid_result = self.include_invalid_result;
        Box::pin(async move {
            if fail {
                return Err(ProviderError::UnsupportedCapability);
            }
            let mut results = Vec::new();
            if include_invalid_result {
                results.push(ProviderSearchResult {
                    title: "Unusable source".to_owned(),
                    url: "javascript:alert(1)".to_owned(),
                    snippet: "This result will be rejected".to_owned(),
                });
            }
            results.push(ProviderSearchResult {
                title: "Native source".to_owned(),
                url: "https://example.test/native".to_owned(),
                snippet: "Native result".to_owned(),
            });
            Ok(results)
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
        include_invalid_result: false,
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
async fn native_search_discloses_rejected_results_as_partial() {
    let calls = Arc::new(AtomicUsize::new(0));
    let provider = Arc::new(NativeSearchFixture {
        route: RouteId::from("native-route"),
        fail: false,
        include_invalid_result: true,
        calls: calls.clone(),
    });
    let context = NativeSearchContext::new(provider, native_route("native-route")).unwrap();
    let tool = loopback_search_tool(Vec::new());

    let output = tool
        .search(
            "fixture query".to_owned(),
            1,
            &CancellationToken::new(),
            Some(&context),
        )
        .await
        .unwrap_or_else(|_| panic!("native search should return usable results"));

    assert_eq!(output.status, "partial");
    assert_eq!(output.results.len(), 1);
    assert_eq!(output.attempts[0].provider, "fixture-native");
    assert_eq!(output.attempts[0].reason, "invalid_results");
    assert_eq!(calls.load(Ordering::SeqCst), 1);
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
        include_invalid_result: false,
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
        include_invalid_result: false,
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
        include_invalid_result: false,
        calls: calls.clone(),
    });
    let context = NativeSearchContext::new(provider, native_route("native-route")).unwrap();
    let tool = loopback_search_tool(Vec::new());
    let cancellation = CancellationToken::new();
    cancellation.cancel();

    assert!(matches!(
        tool.search("fixture query".to_owned(), 1, &cancellation, Some(&context))
            .await,
        Err(super::super::SearchFailure::Cancelled)
    ));
    assert_eq!(calls.load(Ordering::SeqCst), 0);
}
