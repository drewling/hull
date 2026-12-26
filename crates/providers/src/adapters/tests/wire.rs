//! Behaviour every adapter shares, each through its own wire format.

use super::{super::ChatCompletionsAdapter, super::OpenAiAdapter, http::*, *};
use crate::FailureKind;
use hull_core::ArtifactRef;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Wire {
    OpenAi,
    Anthropic,
    Chat,
}
use Wire::{Anthropic, Chat, OpenAi};

fn provider(wire: Wire, endpoint: &str) -> Box<dyn Provider> {
    let id = ProviderId::from("fixture");
    let key = Arc::new(FixtureKey);
    match wire {
        OpenAi => Box::new(OpenAiAdapter::new(id, endpoint, key)),
        Anthropic => Box::new(AnthropicAdapter::new(id, endpoint, key)),
        Chat => Box::new(ChatCompletionsAdapter::new(
            id,
            endpoint,
            Some(key),
            Duration::from_secs(5),
            None,
        )),
    }
}

fn ask(endpoint: &str) -> ProviderRequest {
    request_with_route(
        route_for_provider(endpoint.to_owned(), "fixture"),
        vec![text_message(Role::User, "hi")],
        vec![tool("lookup")],
    )
}

fn encode(wire: Wire, request: &ProviderRequest) -> Result<Value, ProviderError> {
    match wire {
        OpenAi => super::super::openai::request_body(request, false),
        Anthropic => super::super::anthropic::request_body(request),
        Chat => super::super::chat_completions::request_body(request),
    }
}

#[tokio::test]
async fn eof_distinguishes_output_and_unfinished_tools() {
    let openai_text = |delta: &str| json!({"type":"response.output_text.delta","delta":delta});
    let claude_text = json!({"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"hello"}});
    let claude_tool = json!({"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"call_1","name":"lookup","input":{}}});
    let chat_text = json!({"choices":[{"delta":{"content":"hello"}}]});
    let chat_tool = json!({"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call_1","function":{"name":"lookup","arguments":"{"}}]}}]});
    let finished = json!({"choices":[{"delta":{"content":"done"},"finish_reason":"stop"}]});
    let silent = "StreamEnded { after_activity: false }";
    let cut = "StreamEnded { after_activity: true }";
    let unfinished = "StreamEndedDuringToolCall";
    let summary = json!({"type":"response.reasoning_summary_text.delta","delta":"summary"});
    let stray = json!({"type":"response.function_call_arguments.delta","output_index":1,"delta":"private marker"});
    for (wire, body, expected) in [
        (OpenAi, sse(&[json!({"type":"response.created"})]), silent),
        (OpenAi, sse(&[openai_text("")]), silent),
        (OpenAi, sse(&[summary]), cut),
        (OpenAi, sse(&[openai_text("partial")]), cut),
        (
            OpenAi,
            sse(&[json!({"type":"response.output_text.delta","delta":42})]),
            "MalformedResponse",
        ),
        (OpenAi, "data: {not json}\n\n".into(), "MalformedResponse"),
        (OpenAi, sse(&[stray]), "MalformedToolCall"),
        (Anthropic, String::new(), silent),
        (Anthropic, sse(&[claude_text]), cut),
        (Anthropic, sse(&[claude_tool]), unfinished),
        (Chat, String::new(), silent),
        (Chat, sse(&[chat_text]), cut),
        (Chat, sse(&[chat_tool]), unfinished),
        (Chat, sse(&[finished]), "Completed"),
    ] {
        let (endpoint, server) = serve(vec![ok(&body)]);
        let events = events(&*provider(wire, &endpoint), ask(&endpoint)).await;
        server.join().expect("fixture joins");
        match events.last() {
            Some(Err(error)) => {
                assert_eq!(format!("{error:?}"), expected, "{wire:?}: {body}");
                assert!(!error.response_reason().contains("private marker"));
            }
            last => assert!(
                matches!(last, Some(Ok(ProviderEvent::Completed))) && expected == "Completed",
                "{wire:?}: {body}"
            ),
        }
    }
}

#[tokio::test]
async fn stream_errors_keep_the_provider_message_and_category_without_the_credential() {
    let too_long = "prompt is too long: 200005 tokens > 200000 maximum";
    for (wire, code, message, kind) in [
        (
            OpenAi,
            "invalid_request_error",
            "Unsupported parameter: reasoning.effort",
            FailureKind::InvalidRequest,
        ),
        (
            OpenAi,
            "server_error",
            "key fixture-key rejected",
            FailureKind::Transient,
        ),
        (
            Anthropic,
            "overloaded_error",
            "Overloaded",
            FailureKind::Transient,
        ),
        (
            Anthropic,
            "rate_limit_error",
            "Slow down",
            FailureKind::RateLimited,
        ),
        (
            Anthropic,
            "invalid_request_error",
            "max_tokens: must be less than 64000",
            FailureKind::InvalidRequest,
        ),
        (
            Anthropic,
            "invalid_request_error",
            too_long,
            FailureKind::ContextWindowExceeded,
        ),
        (
            Anthropic,
            "invalid_request_error",
            "bad credential fixture-key",
            FailureKind::InvalidRequest,
        ),
    ] {
        let event = if wire == OpenAi {
            json!({"type":"response.failed","response":{"error":{"code":code,"message":message}}})
        } else {
            json!({"type":"error","error":{"type":code,"message":message}})
        };
        let (endpoint, server) = serve(vec![ok(&sse(&[event]))]);
        let events = events(&*provider(wire, &endpoint), ask(&endpoint)).await;
        server.join().expect("fixture joins");
        let Some(Err(error)) = events.into_iter().last() else {
            panic!("expected a stream error");
        };
        assert_eq!(error.failure_kind(), kind, "{message}");
        let rendered = error.to_string();
        if message.contains("fixture-key") {
            assert!(!rendered.contains("fixture-key"), "{rendered}");
        } else {
            assert!(rendered.contains(message), "{rendered}");
        }
    }
}

#[tokio::test]
async fn the_context_limit_is_distinguished_from_other_bad_requests() {
    let claude_rejection = r#"{"type":"error","error":{"type":"invalid_request_error","message":"prompt is too long: 200005 tokens > 200000 maximum"}}"#;
    let claude_truncated = sse(&[
        json!({"type":"message_delta","delta":{"stop_reason":"model_context_window_exceeded"}}),
        json!({"type":"message_stop"}),
    ]);
    let context = FailureKind::ContextWindowExceeded;
    let invalid = FailureKind::InvalidRequest;
    for (wire, status, body, expected) in [
        (
            OpenAi,
            "400 Bad Request",
            r#"{"error":{"code":"context_length_exceeded","message":"too long"}}"#,
            context,
        ),
        (
            OpenAi,
            "422 Unprocessable Entity",
            r#"{"error":{"code":"context_length_exceeded"}}"#,
            context,
        ),
        (
            OpenAi,
            "400 Bad Request",
            r#"{"error":{"code":"invalid_request_error","message":"context length exceeded"}}"#,
            invalid,
        ),
        (OpenAi, "400 Bad Request", "not json", invalid),
        (Anthropic, "400 Bad Request", claude_rejection, context),
        (Anthropic, "200 OK", claude_truncated.as_str(), context),
    ] {
        let (endpoint, server) = serve(vec![reply(status, "", body)]);
        let error = match provider(wire, &endpoint)
            .stream(ask(&endpoint), CancellationToken::new())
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
        assert_eq!(error.failure_kind(), expected, "{body}");
        server.join().expect("fixture joins");
    }
}

fn artifact(bytes: &[u8], media_type: &str) -> ArtifactRef {
    ArtifactRef {
        path: hull_core::ProjectRelativePath::new("attachments/test").unwrap(),
        content_hash: ContentHash::sha256(bytes),
        media_type: Some(media_type.into()),
    }
}

#[test]
fn attachments_are_encoded_for_each_wire() {
    let image = b"image bytes".as_slice();
    let data = "aW1hZ2UgYnl0ZXM=";
    let png = format!("data:image/png;base64,{data}");
    let jpeg = format!("data:image/jpeg;base64,{data}");
    let pdf = "data:application/pdf;base64,JVBERi1ieXRlcw==";
    let notes = "Attached file document.pdf:\nplain notes";
    let file = "application/octet-stream";
    // A media type of "image/..." sends an image block, any other a file block.
    for (wire, bytes, media, expected) in [
        (OpenAi, image, "image/png", json!({"image_url": png})),
        (OpenAi, image, "image/jpeg", json!({"image_url": jpeg})),
        (Chat, image, "image/png", json!({"image_url": {"url": png}})),
        (
            Anthropic,
            image,
            "image/jpeg",
            json!({"source": {"media_type":"image/jpeg", "data":data}}),
        ),
        (
            OpenAi,
            b"%PDF-bytes",
            file,
            json!({"type":"input_file", "file_data": pdf}),
        ),
        (
            Chat,
            b"%PDF-bytes",
            file,
            json!({"file": {"filename":"document.pdf", "file_data": pdf}}),
        ),
        (
            Anthropic,
            b"%PDF-bytes",
            file,
            json!({"title":"document.pdf", "source": {"media_type":"application/pdf", "data":"JVBERi1ieXRlcw=="}}),
        ),
        (
            OpenAi,
            b"plain notes",
            file,
            json!({"type":"input_text", "text": notes}),
        ),
        (Chat, b"plain notes", file, json!(notes)),
        (
            Anthropic,
            b"plain notes",
            file,
            json!({"type":"text", "text": notes}),
        ),
        (
            OpenAi,
            b"original\0bytes",
            file,
            json!({"type":"input_file", "filename":"document.pdf", "file_data":"data:application/octet-stream;base64,b3JpZ2luYWwAYnl0ZXM="}),
        ),
        (Chat, &[0xff, 0xfe], file, Value::Null),
        (Anthropic, &[0xff, 0xfe], file, Value::Null),
    ] {
        let artifact = artifact(bytes, media);
        let block = if media.starts_with("image/") {
            ContentBlock::Image {
                artifact: artifact.clone(),
            }
        } else {
            ContentBlock::File {
                artifact: artifact.clone(),
                name: "document.pdf".into(),
            }
        };
        let message = Message::new(MessageId::new(), Role::User, vec![block]);
        let request = request(String::new(), vec![message], vec![])
            .with_images(vec![(artifact, bytes.to_vec().into())]);
        if expected.is_null() {
            let error = encode(wire, &request).unwrap_err();
            assert!(matches!(error, ProviderError::UnsupportedFile));
            assert_eq!(
                error.to_string(),
                "This provider can’t accept this file. Choose another provider or file."
            );
            continue;
        }
        let body = encode(wire, &request).expect("request body");
        let content = if wire == OpenAi {
            &body["input"][0]["content"]
        } else {
            &body["messages"][0]["content"]
        };
        // Chat sends a lone text file as the whole content.
        let part = if content.is_string() {
            content
        } else {
            &content[0]
        };
        assert_includes(part, &expected);
    }
}

fn assert_includes(actual: &Value, expected: &Value) {
    match expected.as_object() {
        Some(fields) => {
            for (name, value) in fields {
                assert_includes(&actual[name], value);
            }
        }
        None => assert_eq!(actual, expected),
    }
}

#[test]
fn replay_keeps_the_native_call_id_and_the_original_wire_name_and_drops_hook_notes() {
    let (original, call, result, schema) = crate::adapters::shared::wire_name_replay_fixture();
    assert_ne!(original, "a__b");
    let replay = request(
        String::new(),
        vec![
            text_message(Role::HookNote, "must not be sent to the provider"),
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
        vec![schema],
    );
    for (wire, name, call_id, result_id) in [
        (
            OpenAi,
            "/input/0/name",
            "/input/0/call_id",
            "/input/1/call_id",
        ),
        (
            Anthropic,
            "/messages/0/content/0/name",
            "/messages/0/content/0/id",
            "/messages/1/content/0/tool_use_id",
        ),
        (
            Chat,
            "/messages/0/tool_calls/0/function/name",
            "/messages/0/tool_calls/0/id",
            "/messages/1/tool_call_id",
        ),
    ] {
        let body = encode(wire, &replay).expect("valid continuation");
        assert!(!body.to_string().contains("must not be sent"));
        for (pointer, expected) in [
            (name, original.as_str()),
            (call_id, "call-1"),
            (result_id, "call-1"),
        ] {
            assert_eq!(
                body.pointer(pointer),
                Some(&json!(expected)),
                "{wire:?} {pointer}"
            );
        }
    }
}

#[test]
fn tool_result_screenshots_reach_the_model() {
    let call = |name: &str, provider_id: &str| {
        let id = ToolCallId::new();
        let call = ToolCall::new(id, name, json!({}))
            .expect("valid tool call")
            .with_provider_call_id(ProviderCallId::new(provider_id).expect("nonempty provider ID"));
        (id, call)
    };
    let (first_id, first) = call("screenshot", "call_1");
    let (second_id, second) = call("read", "call_2");
    let bytes = b"image bytes".to_vec();
    let artifact = artifact(&bytes, "image/png");
    let result = |id, content| {
        let result = ToolResult::new(id, ToolOutcome::Success { content });
        Message::new(
            MessageId::new(),
            Role::Tool,
            vec![ContentBlock::ToolResult(result)],
        )
    };
    let text = |text: &str| ContentBlock::Text {
        text: text.to_owned(),
    };
    let input = request(
        String::new(),
        vec![
            Message::new(
                MessageId::new(),
                Role::Assistant,
                vec![
                    ContentBlock::ToolCall(first),
                    ContentBlock::ToolCall(second),
                ],
            ),
            result(
                first_id,
                vec![
                    text("captured"),
                    ContentBlock::Image {
                        artifact: artifact.clone(),
                    },
                ],
            ),
            result(second_id, vec![text("read")]),
            Message::new(
                MessageId::new(),
                Role::User,
                vec![
                    text("Look"),
                    ContentBlock::Image {
                        artifact: artifact.clone(),
                    },
                ],
            ),
        ],
        Vec::new(),
    )
    .with_images(vec![(artifact, bytes.into())]);

    let anthropic = encode(Anthropic, &input).unwrap();
    let output = &anthropic["messages"][1]["content"][0]["content"];
    assert_eq!(output[0]["text"], "captured");
    assert_eq!(output[1]["source"]["data"], "aW1hZ2UgYnl0ZXM=");

    let chat = encode(Chat, &input).unwrap();
    assert_eq!(chat["messages"][1]["role"], "tool");
    assert_eq!(chat["messages"][1]["content"], "captured");
    assert_eq!(chat["messages"][2]["role"], "tool");
    assert_eq!(chat["messages"][2]["content"], "read");
    assert_eq!(chat["messages"][3]["role"], "user");
    assert_eq!(chat["messages"][4]["content"][0]["text"], "Look");
    assert!(chat["messages"][4]["content"][1]["image_url"].is_object());
    assert_eq!(
        chat["messages"][3]["content"][0]["image_url"]["url"],
        "data:image/png;base64,aW1hZ2UgYnl0ZXM="
    );
}

#[test]
fn request_output_limits_follow_each_route() {
    let directory = tempfile::tempdir().unwrap();
    let siwc = OpenAiAdapter::with_siwc_and_timeouts(
        ProviderId::from("siwc"),
        Arc::new(crate::adapters::OpenAiSiwcSessionManager::new(directory.path()).unwrap()),
        Duration::from_secs(1),
        None,
    );
    let api_key = provider(OpenAi, "https://api.openai.com/v1");
    let claude = provider(Anthropic, "https://api.anthropic.com");
    let listed = Some(128_000);
    assert_eq!(
        api_key.request_output_limit(Some(8_000), listed),
        Some(8_000)
    );
    assert_eq!(siwc.request_output_limit(Some(8_000), listed), None);
    assert_eq!(claude.request_output_limit(None, listed), listed);
    assert_eq!(
        claude.request_output_limit(Some(8_000), listed),
        Some(8_000)
    );
    assert_eq!(claude.request_output_limit(None, None), None);
}
