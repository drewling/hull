use super::*;

#[tokio::test]
async fn tool_calls_with_no_or_empty_arguments_complete_as_empty_objects() {
    let stream_body = [
        json!({"type":"message_start","message":{"usage":{"input_tokens":2}}}),
        json!({"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"toolu_no_args","name":"no_args","input":{}}}),
        json!({"type":"content_block_stop","index":0}),
        json!({"type":"content_block_start","index":1,"content_block":{"type":"tool_use","id":"toolu_empty_delta","name":"empty_delta","input":{}}}),
        json!({"type":"content_block_delta","index":1,"delta":{"type":"input_json_delta","partial_json":""}}),
        json!({"type":"content_block_stop","index":1}),
        json!({"type":"message_delta","usage":{"output_tokens":1}}),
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
                vec![text_message(Role::User, "run tools")],
                vec![
                    ToolSchema {
                        name: "no_args".to_owned(),
                        version: 1,
                        schema: json!({"type":"object"}),
                        schema_hash: ContentHash::sha256(b"no_args"),
                    },
                    ToolSchema {
                        name: "empty_delta".to_owned(),
                        version: 1,
                        schema: json!({"type":"object"}),
                        schema_hash: ContentHash::sha256(b"empty_delta"),
                    },
                ],
            ),
            CancellationToken::new(),
        )
        .await
        .expect("stream opened");
    let events = stream
        .collect::<Vec<_>>()
        .await
        .into_iter()
        .collect::<Result<Vec<_>, _>>()
        .expect("empty arguments accepted");
    server.join().expect("fixture server joined");
    let completed = events
        .iter()
        .filter_map(|event| match event {
            ProviderEvent::ToolCallComplete {
                provider_call_id,
                arguments,
                ..
            } => Some((provider_call_id.as_str(), arguments)),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(completed.len(), 2);
    assert_eq!(completed[0], ("toolu_no_args", &json!({})));
    assert_eq!(completed[1], ("toolu_empty_delta", &json!({})));
}

#[tokio::test]
async fn cancellation_discards_already_buffered_events_and_emits_only_cancelled() {
    let stream_body = [
        json!({"type":"message_start","message":{"usage":{"input_tokens":2}}}),
        json!({"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}),
        json!({"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"first"}}),
        json!({"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"second"}}),
        json!({"type":"content_block_stop","index":0}),
        json!({"type":"message_delta","usage":{"output_tokens":2}}),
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
    let cancellation = CancellationToken::new();
    let mut stream = adapter
        .stream(
            request(
                endpoint,
                vec![text_message(Role::User, "cancel me")],
                Vec::new(),
            ),
            cancellation.clone(),
        )
        .await
        .expect("stream opened");
    assert!(matches!(
        stream.next().await,
        Some(Ok(ProviderEvent::TextDelta(text))) if text == "first"
    ));
    cancellation.cancel();
    assert!(matches!(
        stream.next().await,
        Some(Err(ProviderError::Cancelled))
    ));
    assert!(stream.next().await.is_none());
    server.join().expect("fixture server joined");
}

#[tokio::test]
async fn malformed_or_truncated_stream_fails_as_protocol_error() {
    let (endpoint, _captured, server) = fixture(
        "200 OK",
        "data: {\"type\":\"message_start\",\"message\":{\"usage\":{\"input_tokens\":1}}}\n"
            .to_owned(),
        None,
    );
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
        .expect("stream opened");
    let events = stream.collect::<Vec<_>>().await;
    server.join().expect("fixture server joined");
    assert!(matches!(events.as_slice(), [Err(ProviderError::Protocol)]));
}

#[tokio::test]
async fn tool_results_reuse_the_native_anthropic_tool_use_id() {
    let call_id = ToolCallId::new();
    let call = ToolCall::new(call_id, "lookup", json!({"q":"x"}))
        .expect("valid tool call")
        .with_provider_call_id(ProviderCallId::new("toolu_kept").expect("nonempty provider ID"));
    let result = ToolResult::new(
        call_id,
        Some(EffectId::new()),
        ToolOutcome::Success {
            content: vec![ContentBlock::Text {
                text: "found".to_owned(),
            }],
        },
    );
    let input = request(
        "http://127.0.0.1:1".to_owned(),
        vec![
            Message::new(
                MessageId::new(),
                Role::Assistant,
                vec![ContentBlock::ToolCall(call)],
            ),
            Message::new(
                MessageId::new(),
                Role::Tool,
                vec![ContentBlock::ToolResult(result)],
            ),
        ],
        Vec::new(),
    );
    let body = super::super::anthropic::request_body(&input).expect("valid tool round trip");
    assert_eq!(body["messages"][0]["content"][0]["id"], "toolu_kept");
    assert_eq!(
        body["messages"][1]["content"][0]["tool_use_id"],
        "toolu_kept"
    );
}

#[tokio::test]
async fn credential_error_is_redacted_and_does_not_send_request() {
    struct Missing;
    impl CredentialSource for Missing {
        fn resolve(&self, _reference: &crate::CredentialRef) -> Result<Secret, AuthError> {
            Err(AuthError::unavailable())
        }
    }
    let adapter = AnthropicAdapter::new(
        ProviderId::from("anthropic"),
        "http://127.0.0.1:1",
        Arc::new(Missing),
    );
    let result = adapter
        .stream(
            request(
                "http://127.0.0.1:1".to_owned(),
                vec![text_message(Role::User, "hi")],
                Vec::new(),
            ),
            CancellationToken::new(),
        )
        .await;
    let Err(error) = result else {
        panic!("expected provider error");
    };
    assert_eq!(error, ProviderError::Authentication);
    assert!(
        AuthError::unavailable()
            .to_string()
            .contains("key_REDACTED")
    );
}
