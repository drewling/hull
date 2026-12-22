use super::*;

#[tokio::test]
async fn messages_stream_maps_text_tool_call_native_id_usage_and_headers() {
    let stream_body = [
        json!({"type":"message_start","message":{"usage":{"input_tokens":5,"cache_read_input_tokens":2,"cache_creation_input_tokens":1}}}),
        json!({"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"toolu_native_12","name":"lookup","input":{}}}),
        json!({"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":"{\"query\":"}}),
        json!({"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":"\"hi\"}"}}),
        json!({"type":"content_block_stop","index":0}),
        json!({"type":"content_block_start","index":1,"content_block":{"type":"text","text":""}}),
        json!({"type":"content_block_delta","index":1,"delta":{"type":"text_delta","text":"Done"}}),
        json!({"type":"content_block_stop","index":1}),
        json!({"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"input_tokens":7,"output_tokens":3,"cache_read_input_tokens":4,"cache_creation_input_tokens":2,"cache_creation":{"ephemeral_5m_input_tokens":1,"ephemeral_1h_input_tokens":1}}}),
        json!({"type":"message_stop"}),
    ]
    .into_iter()
    .map(|data| event(&data))
    .collect::<String>();
    let (endpoint, captured, server) = fixture("200 OK", stream_body, None);
    let adapter = AnthropicAdapter::new(
        ProviderId::from("anthropic"),
        endpoint.clone(),
        Arc::new(FixtureCredentials),
    );
    let tool = ToolSchema {
        name: "lookup".to_owned(),
        version: 1,
        schema: json!({"type":"object","properties":{"query":{"type":"string"}}}),
        schema_hash: ContentHash::sha256(b"lookup-schema"),
    };
    let request = request(
        endpoint,
        vec![text_message(Role::User, "search")],
        vec![tool],
    );
    let provider_stream = adapter
        .stream(request, CancellationToken::new())
        .await
        .expect("HTTP response accepted");
    let events = provider_stream
        .collect::<Vec<_>>()
        .await
        .into_iter()
        .collect::<Result<Vec<_>, _>>()
        .expect("stream events parse");
    server.join().expect("fixture server joined");

    let request = captured.recv().expect("captured HTTP request");
    let lower_headers = request.to_ascii_lowercase();
    assert!(lower_headers.contains("x-api-key: test-key"));
    assert!(lower_headers.contains("anthropic-version: 2023-06-01"));
    let request_body = request.split_once("\r\n\r\n").expect("HTTP body").1;
    let request_json: Value =
        serde_json::from_str(request_body).expect("valid Messages request JSON");
    assert_eq!(request_json["model"], "claude-test-model");
    assert_eq!(request_json["max_tokens"], 128);
    assert_eq!(request_json["stream"], true);
    assert_eq!(request_json["tools"][0]["name"], "lookup");

    assert!(
        events
            .iter()
            .any(|item| matches!(item, ProviderEvent::TextDelta(text) if text == "Done"))
    );
    assert!(events.iter().any(|item| matches!(item,
        ProviderEvent::ToolCallStarted { provider_call_id, name, .. }
            if provider_call_id.as_str() == "toolu_native_12" && name == "lookup"
    )));
    assert!(events.iter().any(|item| matches!(item,
        ProviderEvent::ToolCallComplete { provider_call_id, arguments, .. }
            if provider_call_id.as_str() == "toolu_native_12" && *arguments == json!({"query":"hi"})
    )));
    assert!(events.iter().any(|item| matches!(item,
        ProviderEvent::Usage(usage)
            if usage.context_total == Some(13)
                && usage.input == 7
                && usage.output == 3
                && usage.cache_read == Some(4)
                && usage.cache_write == Some(2)
                && usage.cache_write_details.as_ref().is_some_and(|details|
                    matches!(details, hull_core::CacheWriteDetails::Anthropic {
                        cache_write_5m: Some(1), cache_write_1h: Some(1)
                    }))
    )));
    assert!(matches!(events.last(), Some(ProviderEvent::Completed)));
}

#[tokio::test]
async fn thinking_blocks_stream_their_summary_without_the_signature() {
    let stream_body = [
        json!({"type":"message_start","message":{"usage":{"input_tokens":1}}}),
        json!({"type":"content_block_start","index":0,"content_block":{"type":"thinking","thinking":""}}),
        json!({"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":"Check the parser."}}),
        json!({"type":"content_block_delta","index":0,"delta":{"type":"signature_delta","signature":"SECRET-SIGNATURE"}}),
        json!({"type":"content_block_stop","index":0}),
        json!({"type":"content_block_start","index":1,"content_block":{"type":"thinking","thinking":""}}),
        json!({"type":"content_block_delta","index":1,"delta":{"type":"thinking_delta","thinking":"Then the tests."}}),
        json!({"type":"content_block_stop","index":1}),
        json!({"type":"content_block_start","index":2,"content_block":{"type":"text","text":""}}),
        json!({"type":"content_block_delta","index":2,"delta":{"type":"text_delta","text":"Done"}}),
        json!({"type":"content_block_stop","index":2}),
        json!({"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":3}}),
        json!({"type":"message_stop"}),
    ]
    .into_iter()
    .map(|data| event(&data))
    .collect::<String>();
    let (endpoint, _captured, server) = fixture("200 OK", stream_body, None);
    let adapter = AnthropicAdapter::new(
        ProviderId::from("anthropic"),
        endpoint.clone(),
        Arc::new(FixtureCredentials),
    );
    let events = adapter
        .stream(
            request(endpoint, vec![text_message(Role::User, "hi")], vec![]),
            CancellationToken::new(),
        )
        .await
        .expect("HTTP response accepted")
        .collect::<Vec<_>>()
        .await
        .into_iter()
        .collect::<Result<Vec<_>, _>>()
        .expect("stream events parse");
    server.join().expect("fixture server joined");
    let summary: String = events
        .iter()
        .filter_map(|item| match item {
            ProviderEvent::ReasoningSummaryDelta(delta) => Some(delta.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(summary, "Check the parser.\n\nThen the tests.");
    assert!(events.iter().any(
        |event| matches!(event, ProviderEvent::Usage(usage) if usage.context_total.is_none())
    ));
}

#[test]
fn claude_5_requests_a_thinking_summary_and_older_models_are_left_alone() {
    let body = |model: &str| {
        let route = Route::new(
            RouteId::from("test"),
            ProviderId::from("anthropic"),
            "https://example.com",
            model,
            None,
        );
        let request =
            ProviderRequest::new(route, vec![text_message(Role::User, "hi")], vec![], None)
                .with_effort(Some("high".to_owned()));
        super::super::anthropic::request_body(&request).expect("request body")
    };
    let current = body("claude-sonnet-5-5");
    assert_eq!(
        current["thinking"],
        json!({"type":"adaptive","display":"summarized"})
    );
    assert_eq!(current["output_config"]["effort"], "high");
    for older in [
        "claude-sonnet-4-5-20250929",
        "claude-opus-4-1",
        "claude-3-5-haiku",
    ] {
        assert!(body(older).get("thinking").is_none(), "{older}");
    }
}

#[tokio::test]
async fn stream_error_events_keep_the_provider_message_and_category() {
    for (wire_type, message, kind, shown) in [
        (
            "overloaded_error",
            "Overloaded",
            crate::FailureKind::Transient,
            Some("Overloaded"),
        ),
        (
            "rate_limit_error",
            "Slow down",
            crate::FailureKind::RateLimited,
            Some("Slow down"),
        ),
        (
            "invalid_request_error",
            "max_tokens: must be less than 64000",
            crate::FailureKind::InvalidRequest,
            Some("max_tokens: must be less than 64000"),
        ),
        (
            "invalid_request_error",
            "prompt is too long: 200005 tokens > 200000 maximum",
            crate::FailureKind::ContextWindowExceeded,
            Some("prompt is too long"),
        ),
        (
            "invalid_request_error",
            "bad credential test-key",
            crate::FailureKind::InvalidRequest,
            None,
        ),
    ] {
        let body = event(&json!({"type":"error","error":{"type":wire_type,"message":message}}));
        let (endpoint, _captured, server) = fixture("200 OK", body, None);
        let adapter = AnthropicAdapter::new(
            ProviderId::from("anthropic"),
            endpoint.clone(),
            Arc::new(FixtureCredentials),
        );
        let events = adapter
            .stream(
                request(endpoint, vec![text_message(Role::User, "hi")], vec![]),
                CancellationToken::new(),
            )
            .await
            .expect("HTTP response accepted")
            .collect::<Vec<_>>()
            .await;
        server.join().expect("fixture server joined");
        let Some(Err(error)) = events.into_iter().last() else {
            panic!("expected a stream error");
        };
        assert_eq!(error.failure_kind(), kind);
        let rendered = error.to_string();
        match shown {
            Some(message) => assert!(rendered.contains(message), "{rendered}"),
            None => assert!(!rendered.contains("test-key"), "{rendered}"),
        }
    }
}

#[tokio::test]
async fn anthropic_eof_distinguishes_output_and_unfinished_tools() {
    for (events, expected) in [
        (vec![], 0),
        (
            vec![
                json!({"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"hello"}}),
            ],
            1,
        ),
        (
            vec![
                json!({"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"call_1","name":"lookup","input":{}}}),
            ],
            2,
        ),
    ] {
        let body = events.iter().map(event).collect::<String>();
        let (endpoint, _captured, server) = fixture("200 OK", body, None);
        let adapter = AnthropicAdapter::new(
            ProviderId::from("anthropic"),
            endpoint.clone(),
            Arc::new(FixtureCredentials),
        );
        let events = adapter
            .stream(
                request(endpoint, vec![text_message(Role::User, "hi")], vec![]),
                CancellationToken::new(),
            )
            .await
            .unwrap()
            .collect::<Vec<_>>()
            .await;
        server.join().unwrap();
        assert!(match expected {
            0 => matches!(
                events.last(),
                Some(Err(ProviderError::StreamEnded {
                    after_activity: false
                }))
            ),
            1 => matches!(
                events.last(),
                Some(Err(ProviderError::StreamEnded {
                    after_activity: true
                }))
            ),
            _ => matches!(
                events.last(),
                Some(Err(ProviderError::StreamEndedDuringToolCall))
            ),
        });
    }
}
