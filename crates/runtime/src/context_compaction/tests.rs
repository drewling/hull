use super::{
    CompactionLimits, CountRequest, SplitRequest, count_request_input, covered_summary_projection,
    include_complete_tool_groups, prune_old_tool_outputs, split_for_compaction,
};
use crate::{ContextSourceCause, RuntimeError};
use futures_util::stream;
use hull_core::{ContentBlock, Message, MessageId, Role, ToolCall, ToolOutcome, ToolResult};
use hull_providers::{
    Provider, ProviderError, ProviderEvent, ProviderFuture, ProviderId, ProviderRequest,
    ProviderStream, Route, RouteId,
};
use serde_json::json;
use std::sync::Arc;
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

// Bespoke: counts input tokens from the request text or stalls inside the count.
struct CountingProvider {
    started: Option<Arc<Notify>>,
}

impl Provider for CountingProvider {
    fn count_input_tokens(
        &self,
        request: ProviderRequest,
        _cancellation: CancellationToken,
    ) -> ProviderFuture<'_, Result<u32, ProviderError>> {
        let started = self.started.clone();
        Box::pin(async move {
            if let Some(started) = started {
                started.notify_one();
                std::future::pending::<()>().await;
            }
            let characters = request
                .messages()
                .iter()
                .flat_map(Message::content)
                .map(|block| match block {
                    ContentBlock::Text { text } => text.chars().count(),
                    _ => 0,
                })
                .sum::<usize>();
            u32::try_from(characters).map_err(|_| ProviderError::InvalidRequest)
        })
    }

    fn stream(
        &self,
        _request: ProviderRequest,
        _cancellation: CancellationToken,
    ) -> ProviderFuture<'_, Result<ProviderStream, ProviderError>> {
        Box::pin(async {
            Ok(Box::pin(stream::iter([Ok(ProviderEvent::Completed)])) as ProviderStream)
        })
    }
}

fn count_route() -> Route {
    Route::new(
        RouteId::from("count-test"),
        ProviderId::from("count-test"),
        "https://count.example/v1",
        "fake-model",
        None,
    )
}

fn text_message(text: &str) -> Message {
    Message::new(
        MessageId::new(),
        Role::User,
        vec![ContentBlock::Text {
            text: text.to_owned(),
        }],
    )
}

#[test]
fn covered_summary_replaces_only_a_prefix_with_a_known_boundary() {
    let first = text_message("oldest");
    let covered_through = text_message("covered through");
    let summary = text_message("summary").with_covered_up_to(covered_through.id());
    let recent = text_message("recent");
    let projected =
        covered_summary_projection(&[first, covered_through, summary.clone(), recent.clone()]);
    assert_eq!(
        projected.iter().map(Message::id).collect::<Vec<_>>(),
        vec![summary.id(), recent.id()]
    );

    let stale = text_message("stale summary").with_covered_up_to(MessageId::new());
    let history = vec![recent, stale];
    assert_eq!(covered_summary_projection(&history), history);
}

#[test]
fn model_budget_uses_published_limits_and_explicit_unknown_fallback() {
    let known = CompactionLimits::for_model("claude-haiku-5-5", Some(2_000));
    assert_eq!(known.context_window, 1_000_000);
    assert_eq!(known.output_reserve, 2_000);
    assert!(known.budget(981_000).needs_compaction);

    let unknown = CompactionLimits::for_model("custom", None);
    assert_eq!(unknown.context_window, 32_000);
    assert_eq!(unknown.output_reserve, 20_000);
    assert_eq!(unknown.max_output, 20_000);
}

#[test]
fn summary_request_includes_user_attachments() {
    let artifact = hull_core::ArtifactRef {
        path: hull_core::ProjectRelativePath::new("attachments/image").unwrap(),
        content_hash: hull_core::ContentHash::sha256(b"image"),
        media_type: Some("image/png".into()),
        integrity_commitment: None,
    };
    let file = hull_core::ArtifactRef {
        path: hull_core::ProjectRelativePath::new("attachments/file").unwrap(),
        content_hash: hull_core::ContentHash::sha256(b"file"),
        media_type: Some("application/octet-stream".into()),
        integrity_commitment: None,
    };
    let history = vec![Message::new(
        MessageId::new(),
        Role::User,
        vec![
            ContentBlock::Image {
                artifact: artifact.clone(),
            },
            ContentBlock::File {
                artifact: file.clone(),
                name: "file.bin".into(),
            },
        ],
    )];
    let request = super::build_summary_request(&history, None).unwrap();
    assert!(request.iter().flat_map(Message::content).any(
        |block| matches!(block, ContentBlock::Image { artifact: found } if found == &artifact)
    ));
    assert!(request.iter().flat_map(Message::content).any(
        |block| matches!(block, ContentBlock::File { artifact: found, name } if found == &file && name == "file.bin")
    ));
}

#[tokio::test]
async fn split_uses_provider_count_and_keeps_recent_history_under_target() {
    let history = (0..8)
        .map(|index| text_message(&format!("message-{index}")))
        .collect::<Vec<_>>();
    let route = count_route();
    let split = split_for_compaction(
        SplitRequest {
            count: CountRequest {
                adapter: Arc::new(CountingProvider { started: None }),
                route,
                messages: Vec::new(),
                tools: Vec::new(),
                max_output_tokens: None,
                effort: None,
                images: Vec::new(),
            },
            protected_context: vec![text_message("system")],
            history: history.clone(),
            prompt_history: history,
            recent_token_target: 24,
        },
        CancellationToken::new(),
    )
    .await
    .expect("count succeeds")
    .expect("provider count is supported");

    assert_eq!(split.1.len(), 2);
    assert_eq!(split.0.len(), 6);
}

#[tokio::test]
async fn cancellation_interrupts_provider_preflight_promptly() {
    let started = Arc::new(Notify::new());
    let cancellation = CancellationToken::new();
    let count = count_request_input(
        CountRequest {
            adapter: Arc::new(CountingProvider {
                started: Some(started.clone()),
            }),
            route: count_route(),
            messages: vec![text_message("history")],
            tools: Vec::new(),
            max_output_tokens: None,
            effort: None,
            images: Vec::new(),
        },
        cancellation.clone(),
    );
    let task = tokio::spawn(count);
    started.notified().await;
    cancellation.cancel();

    assert!(matches!(
        task.await.expect("count task joins"),
        Err(RuntimeError::Provider(ProviderError::Cancelled))
    ));
}

#[test]
fn project_instruction_error_retains_io_source_without_exposing_its_text() {
    let error = RuntimeError::ContextSourceUnavailableCause(ContextSourceCause::new(
        std::io::Error::new(std::io::ErrorKind::PermissionDenied, "private project path"),
    ));
    let display = error.to_string();
    let debug = format!("{error:?}");
    let source = std::error::Error::source(&error).expect("typed cause retained");
    let io_source = std::error::Error::source(source).expect("underlying I/O error retained");

    assert_eq!(
        display,
        "project instructions could not be read from the registered project root"
    );
    assert!(!debug.contains("private project path"));
    assert!(io_source.is::<std::io::Error>());
}

#[test]
fn projection_keeps_native_tool_call_and_result_in_the_same_suffix() {
    let call = ToolCall::new(hull_core::ToolCallId::new(), "inspect", json!({"p":"x"})).unwrap();
    let result = ToolResult::new(call.id(), ToolOutcome::Cancelled);
    let messages = vec![
        text_message("old"),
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
    ];
    let split = include_complete_tool_groups(&messages, 1);
    let (older, recent) = messages.split_at(split);
    assert_eq!(older.len(), 1);
    assert_eq!(recent.len(), 2);
    assert_eq!(recent[0].role(), Role::Assistant);
    assert_eq!(recent[1].role(), Role::Tool);
}

#[test]
fn pruning_changes_only_prompt_copy_and_preserves_call_ids() {
    let call_id = hull_core::ToolCallId::new();
    let output = "x".repeat(2_100);
    let mut messages = vec![Message::new(
        MessageId::new(),
        Role::Tool,
        vec![ContentBlock::ToolResult(ToolResult::new(
            call_id,
            ToolOutcome::Success {
                content: vec![ContentBlock::Text { text: output }],
            },
        ))],
    )];
    prune_old_tool_outputs(&mut messages);
    let ContentBlock::ToolResult(result) = &messages[0].content()[0] else {
        panic!("tool result retained")
    };
    assert_eq!(result.call_id(), call_id);
    let ToolOutcome::Success { content } = result.outcome() else {
        panic!("successful output retained")
    };
    let ContentBlock::Text { text } = &content[0] else {
        panic!("text output retained")
    };
    assert!(text.ends_with("\n[truncated]"));
}
