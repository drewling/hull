use super::{http::*, *};
use crate::FailureKind;
use base64::Engine as _;

fn claude(endpoint: &str) -> AnthropicAdapter {
    AnthropicAdapter::new(
        ProviderId::from("anthropic"),
        endpoint,
        Arc::new(FixtureKey),
    )
}

/// Asks Claude once and returns the failure with what was sent.
async fn rejected(reply: String) -> (ProviderError, String) {
    let (endpoint, server) = serve(vec![reply]);
    let asked = request(
        endpoint.clone(),
        vec![text_message(Role::User, "private prompt marker")],
        Vec::new(),
    );
    let Err(error) = claude(&endpoint)
        .stream(asked, CancellationToken::new())
        .await
    else {
        panic!("expected provider error");
    };
    (error, server.join().expect("fixture joins").remove(0))
}

#[tokio::test]
async fn authenticated_http_errors_preserve_status_without_provider_text() {
    let encoded = base64::engine::general_purpose::STANDARD.encode("fixture-key");
    let secrets = [
        "fixture-key",
        encoded.as_str(),
        "sk-ant-secret",
        "header-secret",
        "another-secret",
        "exposed-secret",
        "spaced-secret",
        "spaced-password-secret",
        "spaced-header-secret",
        "user:password",
        "api_key",
        "messages.0.content.0.type",
    ];
    let wait = Some(Duration::from_secs(12));
    for (status, retry_after, expected) in [
        ("401 Unauthorized", None, ProviderError::Authentication),
        ("402 Payment Required", None, ProviderError::Protocol),
        (
            "429 Too Many Requests",
            Some("12"),
            ProviderError::RateLimited { retry_after: wait },
        ),
        ("400 Bad Request", None, ProviderError::InvalidRequest),
        (
            "503 Service Unavailable",
            Some("60"),
            ProviderError::ServiceUnavailable {
                retry_after: Duration::from_secs(60),
            },
        ),
        ("503 Service Unavailable", None, ProviderError::Transient),
        ("409 Conflict", None, ProviderError::Transient),
        (
            "504 Gateway Timeout",
            None,
            ProviderError::TimedOut { source: None },
        ),
    ] {
        let body = json!({"type": "error", "error": {
            "type": "api_error",
            "message": format!("messages.0.content.0.type: Extra inputs are not permitted; bare fixture-key and encoded {encoded}; api_key=sk-ant-secret x-api-key: header-secret password=another-secret API key: exposed-secret api_key = spaced-secret password = spaced-password-secret x-api-key : spaced-header-secret More at https://user:password@provider.example/path")
        }});
        let header = retry_after.map_or_default(|value: &str| format!("Retry-After: {value}\r\n"));
        let (error, sent) = rejected(reply(status, &header, &body.to_string())).await;
        assert!(sent.contains("x-api-key: fixture-key"));
        let ProviderError::HttpResponse {
            status: code,
            source,
            ..
        } = &error
        else {
            panic!("expected HTTP diagnostic metadata");
        };
        assert!(status.starts_with(&code.to_string()));
        // Debug includes the retry delay.
        assert_eq!(format!("{source:?}"), format!("{expected:?}"));
        assert_eq!(error.failure_kind(), expected.failure_kind());
        let mut rendered = format!("{error:?} {error}");
        if *code == 402 {
            assert!(rendered.contains("Payment or credits may be required."));
        }
        let mut cause = std::error::Error::source(&error);
        while let Some(source) = cause {
            rendered.push_str(&source.to_string());
            cause = source.source();
        }
        for secret in secrets {
            assert!(!rendered.contains(secret), "{status}: {secret}");
        }
    }
}

#[tokio::test]
async fn authenticated_errors_show_the_provider_text_and_when_to_retry() {
    let tools = "tools.6.custom.description: Input should be a valid string";
    for (status, header, message, expected, kind) in [
        (
            "400 Bad Request",
            "",
            tools,
            format!("HTTP 400: {tools}"),
            FailureKind::InvalidRequest,
        ),
        (
            "429 Too Many Requests",
            "Retry-After: 120\r\n",
            tools,
            format!("HTTP 429: {tools} Try again in 2 minutes."),
            FailureKind::RateLimited,
        ),
        (
            "504 Gateway Timeout",
            "",
            "Try again after maintenance.",
            "HTTP 504: Request timed out. Try again after maintenance.".to_owned(),
            FailureKind::Transient,
        ),
    ] {
        let body = json!({"error": {"message": message}}).to_string();
        let (error, _) = rejected(reply(status, header, &body)).await;
        assert!(error.to_string().ends_with(&expected), "{error}");
        assert_eq!(error.failure_kind(), kind);
    }
}

#[tokio::test]
async fn compatible_errors_hide_authenticated_echoes_and_keep_keyless_guidance() {
    for (keyed, catalog) in [(false, false), (false, true), (true, false), (true, true)] {
        let encoded = base64::engine::general_purpose::STANDARD.encode("fixture-key");
        let message = format!("bare fixture-key and encoded {encoded}");
        let body = json!({"error": {"message": message}}).to_string();
        let (endpoint, server) = serve(vec![reply("400 Bad Request", "", &body)]);
        let credentials =
            keyed.then(|| Arc::new(FixtureKey) as Arc<dyn super::super::CredentialSource>);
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
            adapter
                .list_models(&route, CancellationToken::new())
                .await
                .err()
        } else {
            let asked = request_with_route(route, vec![text_message(Role::User, "hi")], vec![]);
            adapter.stream(asked, CancellationToken::new()).await.err()
        }
        .expect("expected an error");
        let sent = server.join().unwrap().remove(0).to_ascii_lowercase();
        assert_eq!(sent.contains("authorization: bearer fixture-key"), keyed);
        let rendered = format!("{error:?} {error}");
        assert!(rendered.contains("HTTP 400"));
        assert_eq!(rendered.contains("bare fixture-key"), !keyed);
        assert_eq!(rendered.contains(&encoded), !keyed);
    }
}

#[tokio::test]
async fn cross_host_redirect_is_not_followed_or_forwarded_credentials_and_prompt() {
    let target = TcpListener::bind("127.0.0.1:0").expect("bind target fixture");
    let location = format!(
        "Location: http://localhost:{}/collect\r\n",
        target.local_addr().unwrap().port()
    );
    let (error, sent) = rejected(reply("307 Temporary Redirect", &location, "")).await;
    assert!(sent.contains("x-api-key: fixture-key"));
    assert!(sent.contains("private prompt marker"));
    assert!(matches!(error, ProviderError::Protocol));
    target.set_nonblocking(true).unwrap();
    assert_eq!(
        target.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock,
        "redirect target must not receive the request"
    );
}

#[tokio::test]
async fn a_connection_dropped_before_the_reply_is_temporary() {
    // Closing with the request unread resets the connection; reading it first closes it.
    for (read_all, expected) in [(true, "connection_closed"), (false, "connection_reset")] {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint = format!("http://{}", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            let mut request = vec![0; if read_all { 64 * 1024 } else { 1 }];
            assert_ne!(socket.read(&mut request).unwrap(), 0);
        });
        let asked = request(
            endpoint.clone(),
            vec![text_message(Role::User, "hi")],
            Vec::new(),
        );
        let result = claude(&endpoint)
            .stream(asked, CancellationToken::new())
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
