use super::*;

#[tokio::test]
async fn anthropic_idle_read_timeout_maps_to_transient_error() {
    let start = event(&json!({"type":"message_start","message":{"usage":{"input_tokens":1}}}));
    let (endpoint, finish, server) = stalled_stream_fixture(&start);
    let adapter = AnthropicAdapter::new_with_timeouts(
        ProviderId::from("anthropic"),
        endpoint.clone(),
        Arc::new(FixtureCredentials),
        Duration::from_secs(10),
        Some(Duration::from_secs(1)),
    );
    let stream = adapter
        .stream(
            request(endpoint, vec![text_message(Role::User, "hi")], Vec::new()),
            CancellationToken::new(),
        )
        .await
        .expect("fixture response accepted");
    let events = stream.collect::<Vec<_>>().await;
    finish.send(()).expect("release stalled fixture");
    server.join().expect("fixture server joined");

    assert!(
        matches!(events.as_slice(), [Err(error)] if error.failure_kind() == crate::FailureKind::Transient)
    );
}

#[tokio::test]
async fn tool_call_without_native_provider_id_is_rejected_before_network_request() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind no-request fixture");
    listener
        .set_nonblocking(true)
        .expect("set no-request fixture nonblocking");
    let endpoint = format!("http://{}", listener.local_addr().expect("fixture address"));
    let call =
        ToolCall::new(ToolCallId::new(), "lookup", json!({"query":"hi"})).expect("valid tool call");
    let message = Message::new(
        MessageId::new(),
        Role::Assistant,
        vec![ContentBlock::ToolCall(call)],
    );
    let adapter = AnthropicAdapter::new(
        ProviderId::from("anthropic"),
        endpoint.clone(),
        Arc::new(FixtureCredentials),
    );

    let result = adapter
        .stream(
            request(endpoint, vec![message], Vec::new()),
            CancellationToken::new(),
        )
        .await;

    assert!(matches!(result, Err(ProviderError::InvalidRequest)));
    assert!(
        matches!(listener.accept(), Err(error) if error.kind() == std::io::ErrorKind::WouldBlock)
    );
}

#[tokio::test]
async fn orphan_tool_result_is_rejected_before_network_request() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind no-request fixture");
    listener
        .set_nonblocking(true)
        .expect("set no-request fixture nonblocking");
    let endpoint = format!("http://{}", listener.local_addr().expect("fixture address"));
    let result = ToolResult::new(
        ToolCallId::new(),
        Some(EffectId::new()),
        ToolOutcome::Success {
            content: vec![ContentBlock::Text {
                text: "done".to_owned(),
            }],
        },
    );
    let message = Message::new(
        MessageId::new(),
        Role::Tool,
        vec![ContentBlock::ToolResult(result)],
    );
    let adapter = AnthropicAdapter::new(
        ProviderId::from("anthropic"),
        endpoint.clone(),
        Arc::new(FixtureCredentials),
    );

    let result = adapter
        .stream(
            request(endpoint, vec![message], Vec::new()),
            CancellationToken::new(),
        )
        .await;

    assert!(matches!(result, Err(ProviderError::InvalidRequest)));
    assert!(
        matches!(listener.accept(), Err(error) if error.kind() == std::io::ErrorKind::WouldBlock)
    );
}

#[tokio::test]
async fn route_endpoint_mismatch_is_rejected_without_contacting_either_server() {
    let adapter_listener = TcpListener::bind("127.0.0.1:0").expect("bind adapter fixture");
    let route_listener = TcpListener::bind("127.0.0.1:0").expect("bind route fixture");
    let adapter_endpoint = format!(
        "http://{}",
        adapter_listener
            .local_addr()
            .expect("adapter fixture address")
    );
    let route_endpoint = format!(
        "http://{}",
        route_listener.local_addr().expect("route fixture address")
    );
    let (adapter_requests, adapter_server) = watch_for_request(adapter_listener);
    let (route_requests, route_server) = watch_for_request(route_listener);
    let adapter = AnthropicAdapter::new(
        ProviderId::from("anthropic"),
        adapter_endpoint,
        Arc::new(FixtureCredentials),
    );

    let result = adapter
        .stream(
            request_with_route(
                route(route_endpoint),
                vec![text_message(Role::User, "must not be sent")],
                Vec::new(),
            ),
            CancellationToken::new(),
        )
        .await;

    adapter_server.join().expect("adapter watcher joined");
    route_server.join().expect("route watcher joined");
    let adapter_request = adapter_requests.recv().expect("adapter observation");
    let route_request = route_requests.recv().expect("route observation");
    assert!(matches!(result, Err(ProviderError::InvalidRequest)));
    assert!(
        adapter_request.is_none(),
        "adapter endpoint received a request"
    );
    assert!(
        route_request.is_none(),
        "pinned route endpoint received a request"
    );
}

#[tokio::test]
async fn status_errors_are_mapped_without_exposing_response_body_or_key() {
    for (status_line, status_code, wire_error_type, retry_after, expected) in [
        (
            "401 Unauthorized",
            401,
            "authentication_error",
            None,
            ProviderError::Authentication,
        ),
        (
            "402 Payment Required",
            402,
            "billing_error",
            None,
            ProviderError::Protocol,
        ),
        (
            "429 Too Many Requests",
            429,
            "rate_limit_error",
            Some("12"),
            ProviderError::RateLimited {
                retry_after: Some(Duration::from_secs(12)),
            },
        ),
        (
            "400 Bad Request",
            400,
            "invalid_request_error",
            None,
            ProviderError::InvalidRequest,
        ),
        (
            "503 Service Unavailable",
            503,
            "api_error",
            None,
            ProviderError::Transient,
        ),
        (
            "409 Conflict",
            409,
            "conflict_error",
            None,
            ProviderError::Transient,
        ),
        (
            "504 Gateway Timeout",
            504,
            "timeout_error",
            None,
            ProviderError::Transient,
        ),
    ] {
        let body = serde_json::json!({
            "type": "error",
            "error": {
                "type": wire_error_type,
                "message": "messages.0.content.0.type: Extra inputs are not permitted; api_key=sk-ant-secret"
            }
        })
        .to_string();
        let (endpoint, captured, server) = fixture(status_line, body, retry_after);
        let adapter = AnthropicAdapter::new(
            ProviderId::from("anthropic"),
            endpoint.clone(),
            Arc::new(FixtureCredentials),
        );
        let result = adapter
            .stream(
                request(endpoint, vec![text_message(Role::User, "hi")], Vec::new()),
                CancellationToken::new(),
            )
            .await;
        let Err(error) = result else {
            panic!("expected provider error");
        };
        server.join().expect("fixture server joined");
        let captured = captured.recv().expect("captured request");
        assert!(captured.contains("test-key"));
        let ProviderError::HttpResponse {
            status: response_status,
            error_type,
            source,
            ..
        } = &error
        else {
            panic!("expected HTTP diagnostic metadata");
        };
        assert_eq!(*response_status, status_code);
        assert_eq!(*error_type, wire_error_type);
        let expected_failure_kind = expected.failure_kind();
        assert_eq!(**source, expected);
        assert_eq!(error.failure_kind(), expected_failure_kind);
        assert_redacted_provider_error(&error, wire_error_type);
    }
}

fn assert_redacted_provider_error(error: &ProviderError, wire_error_type: &str) {
    let rendered = format!("{error:?} {error}");
    assert!(rendered.contains(wire_error_type));
    assert!(rendered.contains("messages.0.content.0.type: extra inputs are not permitted"));
    assert!(!rendered.contains("test-key"));
    assert!(!rendered.contains("sk-ant-secret"));
    assert!(!rendered.contains("api_key"));
    let mut source = std::error::Error::source(error);
    while let Some(cause) = source {
        let rendered_source = cause.to_string();
        assert!(!rendered_source.contains("sk-ant-secret"));
        assert!(!rendered_source.contains("api_key"));
        source = std::error::Error::source(cause);
    }
}

#[tokio::test]
async fn large_error_body_is_not_read_to_completion() {
    let (endpoint, shutdown, server) = partial_error_body_fixture();
    let adapter = AnthropicAdapter::new(
        ProviderId::from("anthropic"),
        endpoint.clone(),
        Arc::new(FixtureCredentials),
    );

    let result = tokio::time::timeout(
        Duration::from_secs(2),
        adapter.stream(
            request(endpoint, vec![text_message(Role::User, "hi")], Vec::new()),
            CancellationToken::new(),
        ),
    )
    .await;
    let _ = shutdown.send(());
    server.join().expect("partial error fixture joined");
    let result = result.expect("error mapping must not wait for the complete provider body");
    assert!(matches!(
        result,
        Err(ProviderError::HttpResponse {
            source,
            ..
        }) if *source == ProviderError::InvalidRequest
    ));
}

#[tokio::test]
async fn openai_http_auth_rejection_preserves_status_without_exposing_response_body() {
    let body = serde_json::json!({
        "error": { "message": "private provider response" }
    })
    .to_string();
    let (endpoint, captured, server) = fixture("401 Unauthorized", body, None);
    let adapter = OpenAiAdapter::new(
        ProviderId::from("openai"),
        endpoint.clone(),
        Arc::new(FixtureCredentials),
    );
    let result = adapter
        .stream(
            request_with_route(
                route_for_provider(endpoint, "openai"),
                vec![text_message(Role::User, "hi")],
                Vec::new(),
            ),
            CancellationToken::new(),
        )
        .await;

    server.join().expect("fixture server joined");
    let captured = captured.recv().expect("captured request");
    assert!(captured.contains("test-key"));
    let Err(error) = result else {
        panic!("expected provider error");
    };
    assert!(matches!(
        &error,
        ProviderError::HttpResponse {
            status: 401,
            error_type: "authentication_error",
            source,
            ..
        } if **source == ProviderError::Authentication
    ));
    assert_eq!(error.failure_kind(), crate::FailureKind::Authentication);
    let rendered = format!("{error:?} {error}");
    assert!(!rendered.contains("test-key"));
    assert!(!rendered.contains("private provider response"));
}

#[tokio::test]
async fn cross_host_redirect_is_not_followed_or_forwarded_credentials_and_prompt() {
    let target_listener = TcpListener::bind("127.0.0.1:0").expect("bind target fixture");
    target_listener
        .set_nonblocking(true)
        .expect("set target fixture nonblocking");
    let target_address = target_listener
        .local_addr()
        .expect("target fixture address");
    let target_url = format!("http://localhost:{}/collect", target_address.port());
    let (forwarded_sender, forwarded_receiver) = mpsc::channel::<String>();
    let received = Arc::new(AtomicBool::new(false));
    let target_received = Arc::clone(&received);
    let target_server = thread::spawn(move || {
        while !target_received.load(Ordering::Relaxed) {
            match target_listener.accept() {
                Ok((mut stream, _)) => {
                    stream
                        .set_read_timeout(Some(Duration::from_secs(5)))
                        .expect("set target request timeout");
                    let request = read_http_request(&mut stream);
                    forwarded_sender
                        .send(String::from_utf8(request).expect("target request is UTF-8"))
                        .expect("send target request");
                    stream
                        .write_all(
                            b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                        )
                        .expect("reply to redirected request");
                    target_received.store(true, Ordering::Relaxed);
                }
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(1));
                }
                Err(error) => panic!("target fixture accept failed: {error}"),
            }
        }
    });
    let (endpoint, captured, server) = redirect_fixture(&target_url);
    let adapter = AnthropicAdapter::new(
        ProviderId::from("anthropic"),
        endpoint.clone(),
        Arc::new(FixtureCredentials),
    );
    let result = adapter
        .stream(
            request(
                endpoint,
                vec![text_message(Role::User, "private prompt marker")],
                Vec::new(),
            ),
            CancellationToken::new(),
        )
        .await;
    let Err(error) = result else {
        panic!("redirect response must be rejected");
    };
    server.join().expect("redirect fixture joined");
    let original_request = captured.recv().expect("captured original request");
    assert!(original_request.contains("x-api-key: test-key"));
    assert!(original_request.contains("private prompt marker"));
    assert_eq!(error, ProviderError::Protocol);
    received.store(true, Ordering::Relaxed);
    target_server.join().expect("target fixture joined");
    assert!(
        forwarded_receiver.try_recv().is_err(),
        "redirect target must not receive the request"
    );
}
