use super::*;

#[tokio::test]
#[allow(
    clippy::too_many_lines,
    reason = "One HTTP error scenario checks status mapping, source classification, and redaction together."
)]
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
        let actual_source = source.as_ref();
        assert_eq!(
            std::mem::discriminant(actual_source),
            std::mem::discriminant(&expected)
        );
        assert_eq!(actual_source.failure_kind(), expected.failure_kind());
        if let ProviderError::RateLimited { retry_after } = &expected {
            assert!(matches!(
                actual_source,
                ProviderError::RateLimited { retry_after: actual_retry_after }
                    if actual_retry_after == retry_after
            ));
        }
        assert_eq!(error.failure_kind(), expected.failure_kind());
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
        } if matches!(source.as_ref(), &ProviderError::Authentication)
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
    assert!(matches!(error, ProviderError::Protocol));
    received.store(true, Ordering::Relaxed);
    target_server.join().expect("target fixture joined");
    assert!(
        forwarded_receiver.try_recv().is_err(),
        "redirect target must not receive the request"
    );
}
