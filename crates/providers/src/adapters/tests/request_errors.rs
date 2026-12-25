use super::*;
use crate::FailureKind;

#[tokio::test]
async fn claude_prompt_limit_is_recognized_at_request_and_response_time() {
    let rejection = json!({"type":"error", "error":{"type":"invalid_request_error",
        "message":"prompt is too long: 200005 tokens > 200000 maximum"}});
    let truncated = event(
        &json!({"type":"message_delta","delta":{"stop_reason":"model_context_window_exceeded"}}),
    ) + &event(&json!({"type":"message_stop"}));
    for (status, body) in [
        ("400 Bad Request", rejection.to_string()),
        ("200 OK", truncated),
    ] {
        let (endpoint, _captured, server) = fixture(status, body, None);
        let adapter = AnthropicAdapter::new(
            ProviderId::from("anthropic"),
            endpoint.clone(),
            Arc::new(FixtureCredentials),
        );
        let error = match adapter
            .stream(
                request(endpoint, vec![text_message(Role::User, "hi")], vec![]),
                CancellationToken::new(),
            )
            .await
        {
            Err(error) => error,
            Ok(stream) => {
                let Some(Err(error)) = stream.collect::<Vec<_>>().await.pop() else {
                    panic!("expected truncated response");
                };
                error
            }
        };
        assert_eq!(error.failure_kind(), FailureKind::ContextWindowExceeded);
        server.join().unwrap();
    }
}

#[tokio::test]
async fn authenticated_http_errors_preserve_status_without_provider_text() {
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
            Some("60"),
            ProviderError::ServiceUnavailable {
                retry_after: Duration::from_secs(60),
            },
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
            ProviderError::TimedOut { source: None },
        ),
    ] {
        let body = serde_json::json!({
            "type": "error",
            "error": {
                "type": wire_error_type,
                "message": "messages.0.content.0.type: Extra inputs are not permitted; bare test-key and encoded dGVzdC1rZXk=; api_key=sk-ant-secret x-api-key: header-secret password=another-secret API key: exposed-secret api_key = spaced-secret password = spaced-password-secret x-api-key : spaced-header-secret More at https://user:password@provider.example/path"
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
            source,
            ..
        } = &error
        else {
            panic!("expected HTTP diagnostic metadata");
        };
        assert_eq!(*response_status, status_code);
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
        if let ProviderError::ServiceUnavailable { retry_after } = &expected {
            assert!(
                matches!(actual_source, ProviderError::ServiceUnavailable { retry_after: actual } if actual == retry_after)
            );
        }
        assert_eq!(error.failure_kind(), expected.failure_kind());
        let rendered = format!("{error:?} {error}");
        assert!(!rendered.contains("messages.0.content.0.type"));
        assert!(!rendered.contains("dGVzdC1rZXk="));
        if status_code == 402 {
            assert!(rendered.contains("Payment or credits may be required."));
        }
        if status_code == 504 {
            assert!(rendered.contains("timed out"));
        }
        assert!(!rendered.contains("test-key"));
        assert!(!rendered.contains("sk-ant-secret"));
        assert!(!rendered.contains("header-secret"));
        assert!(!rendered.contains("another-secret"));
        assert!(!rendered.contains("exposed-secret"));
        assert!(!rendered.contains("spaced-secret"));
        assert!(!rendered.contains("spaced-password-secret"));
        assert!(!rendered.contains("spaced-header-secret"));
        assert!(!rendered.contains("user:password"));
        assert!(!rendered.contains("api_key"));
        let mut source = std::error::Error::source(&error);
        while let Some(cause) = source {
            let rendered_source = cause.to_string();
            assert!(!rendered_source.contains("sk-ant-secret"));
            assert!(!rendered_source.contains("api_key"));
            source = std::error::Error::source(cause);
        }
    }
}

#[tokio::test]
async fn timeout_http_errors_keep_the_status_and_explain_the_timeout() {
    let body = "{\"error\":{\"message\":\"Try again after maintenance.\"}}".to_owned();
    let (endpoint, _requests, server) = fixture("504 Gateway Timeout", body, None);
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
        panic!("expected timeout response");
    };
    server.join().expect("fixture server joined");

    assert!(matches!(
        &error,
        ProviderError::HttpResponse {
            status: 504,
            source,
            ..
        } if matches!(source.response_cause(), ProviderError::TimedOut { .. })
    ));
    assert_eq!(error.failure_kind(), FailureKind::Transient);
    assert_eq!(
        error.to_string(),
        "The provider returned HTTP 504: Request timed out. Try again after maintenance."
    );
}

#[tokio::test]
async fn compatible_errors_hide_authenticated_echoes_and_keep_keyless_guidance() {
    for keyed in [false, true] {
        for catalog in [false, true] {
            let body =
                serde_json::json!({"error": {"message": "bare test-key and encoded dGVzdC1rZXk="}})
                    .to_string();
            let (endpoint, captured, server) = fixture("400 Bad Request", body, None);
            let credentials =
                keyed.then(|| Arc::new(FixtureCredentials) as Arc<dyn CredentialSource>);
            let adapter = super::super::ChatCompletionsAdapter::new(
                ProviderId::from("compatible"),
                endpoint.clone(),
                credentials,
                Duration::from_secs(5),
                None,
            );
            let route = Route::new(
                RouteId::from("fixture"),
                ProviderId::from("compatible"),
                endpoint,
                "model",
                keyed.then(|| crate::CredentialRef::from("fixture")),
            );
            let error = if catalog {
                let Err(error) = adapter.list_models(&route, CancellationToken::new()).await else {
                    panic!("expected catalog error");
                };
                error
            } else {
                let Err(error) = adapter
                    .stream(
                        request_with_route(route, vec![text_message(Role::User, "hi")], vec![]),
                        CancellationToken::new(),
                    )
                    .await
                else {
                    panic!("expected stream error");
                };
                error
            };
            server.join().unwrap();
            let request = captured.recv().unwrap();
            assert_eq!(
                request
                    .to_ascii_lowercase()
                    .contains("authorization: bearer test-key"),
                keyed
            );
            let rendered = format!("{error:?} {error}");
            assert!(rendered.contains("HTTP 400"));
            if keyed {
                assert!(!rendered.contains("test-key"));
                assert!(!rendered.contains("dGVzdC1rZXk="));
            } else {
                assert!(rendered.contains("bare test-key"));
            }
        }
    }
}

#[tokio::test]
async fn cross_host_redirect_is_not_followed_or_forwarded_credentials_and_prompt() {
    let target_listener = TcpListener::bind("127.0.0.1:0").expect("bind target fixture");
    let target_address = target_listener
        .local_addr()
        .expect("target fixture address");
    let target_url = format!("http://localhost:{}/collect", target_address.port());
    let (forwarded_sender, forwarded_receiver) = mpsc::channel::<String>();
    let target_server = thread::spawn(move || {
        loop {
            let (mut stream, _) = target_listener.accept().expect("accept target connection");
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .expect("set target request timeout");
            let mut first_byte = [0];
            stream
                .peek(&mut first_byte)
                .expect("read target connection");
            if first_byte[0] == 0 {
                break;
            }
            let request = read_http_request(&mut stream);
            forwarded_sender
                .send(String::from_utf8(request).expect("target request is UTF-8"))
                .expect("send target request");
            stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                .expect("reply to redirected request");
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
    server.join().expect("redirect fixture joined");
    let original_request = captured.recv().expect("captured original request");
    drop(TcpStream::connect(target_address).expect("close target fixture connection"));
    target_server.join().expect("target fixture joined");
    let Err(error) = result else {
        panic!("redirect response must be rejected");
    };
    assert!(original_request.contains("x-api-key: test-key"));
    assert!(original_request.contains("private prompt marker"));
    assert!(matches!(error, ProviderError::Protocol));
    assert!(
        forwarded_receiver.try_recv().is_err(),
        "redirect target must not receive the request"
    );
}

#[tokio::test]
async fn authenticated_errors_show_the_provider_text_and_when_to_retry() {
    for (status_line, retry_after, expected) in [
        (
            "400 Bad Request",
            None,
            "HTTP 400: tools.6.custom.description: Input should be a valid string",
        ),
        (
            "429 Too Many Requests",
            Some("120"),
            "HTTP 429: tools.6.custom.description: Input should be a valid string Try again in 2 minutes.",
        ),
    ] {
        let body = serde_json::json!({"type": "error", "error": {
            "type": "invalid_request_error",
            "message": "tools.6.custom.description: Input should be a valid string"
        }})
        .to_string();
        let (endpoint, _captured, server) = fixture(status_line, body, retry_after);
        let adapter = AnthropicAdapter::new(
            ProviderId::from("anthropic"),
            endpoint.clone(),
            Arc::new(FixtureCredentials),
        );
        let Err(error) = adapter
            .stream(
                request(endpoint, vec![text_message(Role::User, "hi")], Vec::new()),
                CancellationToken::new(),
            )
            .await
        else {
            panic!("expected provider error");
        };
        server.join().unwrap();
        assert!(error.to_string().ends_with(expected), "{error}");
    }
}

#[tokio::test]
async fn retryable_statuses_preserve_retry_after_headers() {
    let date = httpdate::fmt_http_date(std::time::SystemTime::now() + Duration::from_secs(60));
    for (status, rate_limited) in [
        ("429 Too Many Requests", true),
        ("503 Service Unavailable", false),
    ] {
        for header in [Some("60"), Some(date.as_str()), None, Some("invalid")] {
            let (endpoint, _captured, server) = fixture(status, "{}".into(), header);
            let adapter = AnthropicAdapter::new(
                ProviderId::from("anthropic"),
                endpoint.clone(),
                Arc::new(FixtureCredentials),
            );
            let error = adapter
                .stream(
                    request(endpoint, vec![text_message(Role::User, "hi")], vec![]),
                    CancellationToken::new(),
                )
                .await
                .err()
                .unwrap();
            server.join().unwrap();
            let delay = match error.response_cause() {
                ProviderError::RateLimited { retry_after } => *retry_after,
                ProviderError::ServiceUnavailable { retry_after } => Some(*retry_after),
                ProviderError::Transient => None,
                other => panic!("unexpected error: {other:?}"),
            };
            assert_eq!(
                error.failure_kind(),
                if rate_limited {
                    FailureKind::RateLimited
                } else {
                    FailureKind::Transient
                }
            );
            if header.is_some_and(|h| h != "invalid") {
                assert!(delay.unwrap() >= Duration::from_secs(58));
            } else {
                assert!(delay.is_none());
            }
        }
    }
}

#[tokio::test]
async fn a_connection_dropped_before_the_reply_is_temporary() {
    use std::io::Read as _;
    // Closing with the request unread resets the connection; reading it first closes it.
    for (read_all, expected) in [(true, "connection_closed"), (false, "connection_reset")] {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint = format!("http://{}", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            let mut request = vec![0; if read_all { 64 * 1024 } else { 1 }];
            assert_ne!(socket.read(&mut request).unwrap(), 0);
        });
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
        server.join().unwrap();
        let Err(error) = result else {
            panic!("expected a dropped connection");
        };
        assert_eq!(error.failure_kind(), FailureKind::Transient);
        assert_eq!(error.connection_failure(), Some(expected));
        assert!(
            error
                .to_string()
                .contains("connection to the provider dropped")
        );
    }
}
