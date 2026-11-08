use super::*;

#[tokio::test]
async fn search_429_cools_one_route_before_fallback_and_skips_its_next_attempt() {
    let fixture: Value = serde_json::from_str(include_str!(
        "../../../../../../missions/hull-v2/slices/03-web-search/fixtures/rate-limit-retry-after.json"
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
    let exa = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let exa_endpoint = format!("http://{}", exa.local_addr().unwrap());
    let exa_server = tokio::spawn(serve_responses(
        exa,
        vec![rate_limit_response(response_fixture, &headers)],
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
    let cancellation = CancellationToken::new();

    let first = tool
        .search("bounded test query".to_owned(), 4, &cancellation, None)
        .await
        .unwrap_or_else(|_| panic!("first loopback search returns a bounded result"));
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
        .search("repeat query".to_owned(), 4, &cancellation, None)
        .await
        .unwrap_or_else(|_| panic!("fallback loopback search returns a bounded result"));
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
    assert_eq!(exa_requests.len(), fixture_request_count(expected));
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
        "../../../../../../missions/hull-v2/slices/03-web-search/fixtures/rate-limit-no-retry-after.json"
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
        vec![rate_limit_response(response_fixture, "")],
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
        fixture_request_count(expected),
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
async fn rejected_credentials_are_distinct_from_provider_outages() {
    let exa = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let exa_endpoint = format!("http://{}", exa.local_addr().unwrap());
    let exa_server = tokio::spawn(serve_responses(
        exa,
        vec![response(
            401,
            "Unauthorized",
            "",
            "invalid credential private detail",
        )],
    ));

    let tavily = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let tavily_endpoint = format!("http://{}", tavily.local_addr().unwrap());
    let tavily_server = tokio::spawn(serve_responses(
        tavily,
        vec![response(
            503,
            "Service Unavailable",
            "",
            "private upstream detail",
        )],
    ));
    let tool = loopback_search_tool(vec![
        search_provider(ProviderKind::Exa, "exa-fixture-secret", exa_endpoint),
        search_provider(
            ProviderKind::Tavily,
            "tavily-fixture-secret",
            tavily_endpoint,
        ),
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
    assert_eq!(exa_server.await.unwrap().len(), 1);
    assert_eq!(tavily_server.await.unwrap().len(), 1);

    assert_eq!(output.status, "unavailable");
    let exa_attempt = output
        .attempts
        .iter()
        .find(|attempt| attempt.provider == "exa")
        .unwrap_or_else(|| panic!("Exa credential rejection should be reported"));
    assert_eq!(exa_attempt.reason, "credential_rejected");
    let tavily_attempt = output
        .attempts
        .iter()
        .find(|attempt| attempt.provider == "tavily")
        .unwrap_or_else(|| panic!("Tavily outage should be reported"));
    assert_eq!(tavily_attempt.reason, "provider_unavailable");

    let serialized = serde_json::to_string(&output).unwrap();
    assert!(!serialized.contains("invalid credential private detail"));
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
