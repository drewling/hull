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
            if usage.input == 7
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
async fn messages_stream_ignores_unknown_events_and_content_blocks() {
    let stream_body = [
        json!({"type":"message_start","message":{"usage":{"input_tokens":1}}}),
        json!({"type":"ping"}),
        json!({"type":"future_event","payload":"must not surface"}),
        json!({"type":"content_block_start","index":0,"content_block":{"type":"server_tool_use","id":"srvtool_1","name":"search","input":{}}}),
        json!({"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":"{\"query\":\"hidden\"}"}}),
        json!({"type":"content_block_delta","index":0,"delta":{"type":"signature_delta","signature":"redacted"}}),
        json!({"type":"content_block_stop","index":0}),
        json!({"type":"content_block_start","index":1,"content_block":{"type":"text","text":""}}),
        json!({"type":"content_block_delta","index":1,"delta":{"type":"text_delta","text":"visible"}}),
        json!({"type":"content_block_stop","index":1}),
        json!({"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":1}}),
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

    let stream = adapter
        .stream(
            request(endpoint, vec![text_message(Role::User, "hi")], Vec::new()),
            CancellationToken::new(),
        )
        .await
        .expect("HTTP response accepted");
    let events = stream.collect::<Vec<_>>().await;
    server.join().expect("fixture server joined");
    let events = events
        .into_iter()
        .collect::<Result<Vec<_>, _>>()
        .expect("unknown event and block extensions are ignored");

    assert!(matches!(
        events.as_slice(),
        [
            ProviderEvent::TextDelta(text),
            ProviderEvent::Usage(usage),
            ProviderEvent::Completed,
        ] if text == "visible"
            && usage.input == 1
            && usage.output == 1
            && usage.cache_read.is_none()
            && usage.cache_write.is_none()
            && usage.cache_write_details.is_none()
    ));
}

#[tokio::test]
async fn messages_stream_protocol_diagnostic_contains_only_safe_event_tokens() {
    let secret_payload = "do-not-log-this-tool-argument";
    let stream_body = [
        json!({"type":"message_start","message":{"usage":{"input_tokens":1}}}),
        json!({"type":"content_block_delta","index":7,"delta":{"type":"input_json_delta","partial_json":secret_payload}}),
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

    let stream = adapter
        .stream(
            request(endpoint, vec![text_message(Role::User, "hi")], Vec::new()),
            CancellationToken::new(),
        )
        .await
        .expect("HTTP response accepted");
    let events = stream.collect::<Vec<_>>().await;
    server.join().expect("fixture server joined");

    let error = events
        .into_iter()
        .find_map(Result::err)
        .expect("invalid tool delta reports a protocol diagnostic");
    let ProviderError::ProtocolDiagnostic { diagnostic, .. } = &error else {
        panic!("expected a protocol diagnostic");
    };
    assert_eq!(diagnostic.http_status, Some(200));
    assert_eq!(diagnostic.error_type, None);
    assert_eq!(diagnostic.event_type, "content_block_delta");
    assert_eq!(diagnostic.block_type, None);
    assert_eq!(diagnostic.delta_type, Some("input_json_delta"));
    assert_eq!(
        diagnostic.event_types.as_ref(),
        ["message_start", "content_block_delta"]
    );
    assert_eq!(diagnostic.open_tool_blocks, 0);
    assert_eq!(diagnostic.stop_reason, None);
    assert!(!diagnostic.stop_seen);
    assert!(!error.to_string().contains(secret_payload));
}

#[tokio::test]
async fn anthropic_long_tool_alias_round_trips_history_schema_and_arguments() {
    let canonical_name = "project.update_lead_seat_instructions";
    let alias = super::super::shared::wire_tool_name(canonical_name);
    assert!(alias.len() <= 64);
    let schema = json!({
        "type":"object",
        "properties":{"seat_id":{"type":"string"},"instructions":{"type":"string"}},
    });
    let tool = ToolSchema {
        name: canonical_name.to_owned(),
        version: 1,
        schema: schema.clone(),
        schema_hash: ContentHash::sha256(canonical_name.as_bytes()),
    };
    let historical_call_id = ToolCallId::new();
    let historical_call = ToolCall::new(
        historical_call_id,
        canonical_name,
        json!({"seat_id":"seat-1","instructions":"previous"}),
    )
    .expect("valid historical tool call")
    .with_provider_call_id(ProviderCallId::new("toolu_previous").expect("provider call ID"));
    let historical_result = ToolResult::new(
        historical_call_id,
        Some(EffectId::new()),
        ToolOutcome::Success {
            content: vec![ContentBlock::Text {
                text: "updated".to_owned(),
            }],
        },
    );
    let response_arguments = json!({"seat_id":"seat-2","instructions":"current"});
    let stream_body = [
        json!({"type":"message_start","message":{"usage":{"input_tokens":1}}}),
        json!({"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"toolu_current","name":alias,"input":{}}}),
        json!({"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":response_arguments.to_string()}}),
        json!({"type":"message_delta","delta":{"stop_reason":"tool_use"},"usage":{"output_tokens":1}}),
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
    let input = request(
        endpoint,
        vec![
            Message::new(
                MessageId::new(),
                Role::Assistant,
                vec![ContentBlock::ToolCall(historical_call)],
            ),
            Message::new(
                MessageId::new(),
                Role::Tool,
                vec![ContentBlock::ToolResult(historical_result)],
            ),
            text_message(Role::User, "continue"),
        ],
        vec![tool],
    );

    let stream = adapter
        .stream(input, CancellationToken::new())
        .await
        .expect("HTTP response accepted");
    let events = stream.collect::<Vec<_>>().await;
    let captured = captured.recv().expect("captured Anthropic request");
    server.join().expect("fixture server joined");
    let body: Value = serde_json::from_str(
        captured
            .split("\r\n\r\n")
            .nth(1)
            .expect("HTTP request body"),
    )
    .expect("valid request JSON");

    assert_eq!(body["tools"][0]["name"], alias);
    assert_eq!(body["tools"][0]["input_schema"], schema);
    assert_eq!(body["messages"][0]["content"][0]["name"], alias);
    assert_eq!(
        body["messages"][0]["content"][0]["input"],
        json!({"seat_id":"seat-1","instructions":"previous"})
    );
    assert!(events.iter().all(Result::is_ok));
    assert!(events.iter().any(|event| matches!(
        event,
        Ok(ProviderEvent::ToolCallComplete { name, arguments, .. })
            if name == canonical_name && arguments == &response_arguments
    )));
}

#[tokio::test]
async fn unrequested_anthropic_tool_start_emits_a_dispatch_marker() {
    let provider_call_id = "toolu-private-id";
    let unrequested_name = "project.read_file";
    let stream_body = [
        json!({"type":"message_start","message":{"usage":{"input_tokens":1}}}),
        json!({"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":provider_call_id,"name":unrequested_name,"input":{}}}),
        json!({"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":"{}"}}),
        json!({"type":"message_delta","delta":{"stop_reason":"tool_use"},"usage":{"output_tokens":1}}),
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
        name: unrequested_name.to_owned(),
        version: 1,
        schema: json!({"type":"object","properties":{"path":{"type":"string"}}}),
        schema_hash: ContentHash::sha256(unrequested_name.as_bytes()),
    };

    let stream = adapter
        .stream(
            request(endpoint, vec![text_message(Role::User, "find")], vec![tool]),
            CancellationToken::new(),
        )
        .await
        .expect("HTTP response accepted");
    let events = stream.collect::<Vec<_>>().await;
    let captured = captured.recv().expect("captured Anthropic request");
    server.join().expect("fixture server joined");
    let body: Value = serde_json::from_str(
        captured
            .split("\r\n\r\n")
            .nth(1)
            .expect("HTTP request body"),
    )
    .expect("valid request JSON");
    assert_ne!(body["tools"][0]["name"], unrequested_name);
    assert!(events.iter().all(Result::is_ok));
    assert!(events.iter().any(|event| matches!(
        event,
        Ok(ProviderEvent::ToolCallStarted {
            index: 0,
            provider_call_id: id,
            name,
        }) if id.as_str() == provider_call_id && name == unrequested_name
    )));
    assert!(
        events
            .iter()
            .any(|event| matches!(event, Ok(ProviderEvent::ToolCallNotRequested { index: 0 })))
    );
    assert!(events.iter().any(|event| matches!(
        event,
        Ok(ProviderEvent::ToolCallComplete {
            index: 0,
            name,
            ..
        }) if name == unrequested_name
    )));
}

#[tokio::test]
async fn open_tool_block_stopped_by_max_tokens_is_a_typed_truncation() {
    let stream_body = [
        json!({"type":"message_start","message":{"usage":{"input_tokens":5}}}),
        json!({"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"toolu_truncated_open","name":"lookup","input":{}}}),
        json!({"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":"{\"query\":"}}),
        json!({"type":"message_delta","delta":{"stop_reason":"max_tokens"},"usage":{"output_tokens":128}}),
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
    let tool = ToolSchema {
        name: "lookup".to_owned(),
        version: 1,
        schema: json!({"type":"object"}),
        schema_hash: ContentHash::sha256(b"lookup"),
    };

    let stream = adapter
        .stream(
            request(endpoint, vec![text_message(Role::User, "find")], vec![tool]),
            CancellationToken::new(),
        )
        .await
        .expect("HTTP response accepted");
    let events = stream.collect::<Vec<_>>().await;
    server.join().expect("fixture server joined");
    assert!(matches!(
        events.last(),
        Some(Err(ProviderError::MaxTokens {
            max_output_tokens: 128
        }))
    ));
    assert!(events.iter().any(|event| matches!(
        event,
        Ok(ProviderEvent::Usage(usage)) if usage.input == 5 && usage.output == 128
    )));
    assert!(!events.iter().any(|event| matches!(
        event,
        Ok(ProviderEvent::ToolCallComplete { .. } | ProviderEvent::Completed)
    )));
}

#[tokio::test]
async fn closed_tool_block_stopped_by_max_tokens_is_a_typed_truncation() {
    let stream_body = [
        json!({"type":"message_start","message":{"usage":{"input_tokens":5}}}),
        json!({"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"toolu_truncated_closed","name":"lookup","input":{}}}),
        json!({"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":"{\"query\":"}}),
        json!({"type":"content_block_stop","index":0}),
        json!({"type":"message_delta","delta":{"stop_reason":"max_tokens"},"usage":{"output_tokens":600}}),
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
    let tool = ToolSchema {
        name: "lookup".to_owned(),
        version: 1,
        schema: json!({"type":"object"}),
        schema_hash: ContentHash::sha256(b"lookup"),
    };

    let stream = adapter
        .stream(
            ProviderRequest::new(
                route(endpoint),
                vec![text_message(Role::User, "find")],
                vec![tool],
                Some(600),
            ),
            CancellationToken::new(),
        )
        .await
        .expect("HTTP response accepted");
    let events = stream.collect::<Vec<_>>().await;
    server.join().expect("fixture server joined");
    assert!(matches!(
        events.last(),
        Some(Err(ProviderError::MaxTokens {
            max_output_tokens: 600
        }))
    ));
    assert!(events.iter().any(|event| matches!(
        event,
        Ok(ProviderEvent::Usage(usage)) if usage.input == 5 && usage.output == 600
    )));
    assert!(!events.iter().any(|event| matches!(
        event,
        Ok(ProviderEvent::ToolCallComplete { .. } | ProviderEvent::Completed)
    )));
}

#[tokio::test]
async fn message_stop_completes_open_tool_with_accumulated_arguments() {
    let stream_body = [
        json!({"type":"message_start","message":{"usage":{"input_tokens":2}}}),
        json!({"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"toolu_args","name":"lookup","input":{}}}),
        json!({"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":"{\"query\":\"wake\"}"}}),
        json!({"type":"message_delta","delta":{"stop_reason":"tool_use"},"usage":{"output_tokens":1}}),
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
    let tool = ToolSchema {
        name: "lookup".to_owned(),
        version: 1,
        schema: json!({"type":"object"}),
        schema_hash: ContentHash::sha256(b"lookup"),
    };

    let stream = adapter
        .stream(
            request(endpoint, vec![text_message(Role::User, "find")], vec![tool]),
            CancellationToken::new(),
        )
        .await
        .expect("HTTP response accepted");
    let events = stream.collect::<Vec<_>>().await;
    server.join().expect("fixture server joined");
    let events = events
        .into_iter()
        .collect::<Result<Vec<_>, _>>()
        .expect("message_stop completes valid accumulated tool input");

    assert!(events.iter().any(|item| matches!(item,
        ProviderEvent::ToolCallComplete {
            provider_call_id,
            arguments,
            ..
        } if provider_call_id.as_str() == "toolu_args"
            && *arguments == json!({"query":"wake"})
    )));
    assert!(matches!(events.last(), Some(ProviderEvent::Completed)));
}

#[tokio::test]
async fn duplicate_message_stop_is_ignored_without_duplicate_terminal_events() {
    let stream_body = [
        json!({"type":"message_start","message":{"usage":{"input_tokens":1}}}),
        json!({"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":1}}),
        json!({"type":"message_stop"}),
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

    let stream = adapter
        .stream(
            request(
                endpoint,
                vec![text_message(Role::User, "hello")],
                Vec::new(),
            ),
            CancellationToken::new(),
        )
        .await
        .expect("HTTP response accepted");
    let events = stream.collect::<Vec<_>>().await;
    server.join().expect("fixture server joined");
    let events = events
        .into_iter()
        .collect::<Result<Vec<_>, _>>()
        .expect("duplicate message_stop is ignored");

    assert!(matches!(
        events.as_slice(),
        [ProviderEvent::Usage(_), ProviderEvent::Completed]
    ));
}

#[tokio::test]
async fn malformed_open_tool_input_at_message_stop_reports_bounded_context() {
    let untrusted_stop_reason = "private-provider-stop-reason";
    let mut stream_events = vec![
        json!({"type":"message_start","message":{"usage":{"input_tokens":2}}}),
        json!({"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"toolu_partial","name":"lookup","input":{}}}),
        json!({"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":"{"}}),
        json!({"type":"message_delta","delta":{"stop_reason":untrusted_stop_reason},"usage":{"output_tokens":1}}),
    ];
    stream_events.extend((0..8).map(|_| json!({"type":"ping"})));
    stream_events.push(json!({"type":"message_stop"}));
    let stream_body = stream_events
        .into_iter()
        .map(|data| event(&data))
        .collect::<String>();
    let (endpoint, _captured, server) = fixture("200 OK", stream_body, None);
    let adapter = AnthropicAdapter::new(
        ProviderId::from("anthropic"),
        endpoint.clone(),
        Arc::new(FixtureCredentials),
    );
    let tool = ToolSchema {
        name: "lookup".to_owned(),
        version: 1,
        schema: json!({"type":"object"}),
        schema_hash: ContentHash::sha256(b"lookup"),
    };

    let stream = adapter
        .stream(
            request(endpoint, vec![text_message(Role::User, "find")], vec![tool]),
            CancellationToken::new(),
        )
        .await
        .expect("HTTP response accepted");
    let events = stream.collect::<Vec<_>>().await;
    server.join().expect("fixture server joined");
    let error = events
        .into_iter()
        .find_map(Result::err)
        .expect("invalid partial input must remain a protocol failure");

    let ProviderError::ProtocolDiagnostic { diagnostic, .. } = &error else {
        panic!("expected a protocol diagnostic");
    };
    assert_eq!(diagnostic.event_type, "message_stop");
    assert_eq!(diagnostic.open_tool_blocks, 1);
    assert_eq!(diagnostic.stop_reason, Some("other"));
    assert!(diagnostic.stop_seen);
    assert_eq!(
        diagnostic.event_types.as_ref(),
        [
            "message_start",
            "content_block_start",
            "content_block_delta",
            "message_delta",
            "ping",
            "ping",
            "ping",
            "ping",
            "ping",
            "ping",
            "ping",
            "ping",
        ]
    );
    assert!(std::error::Error::source(&error).is_some());
    assert!(!error.to_string().contains(untrusted_stop_reason));
}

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
