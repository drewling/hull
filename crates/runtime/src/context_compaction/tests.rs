use super::{
    CountRequest, SplitRequest, count_request_input, covered_summary_projection,
    include_complete_tool_groups, prune_old_tool_outputs, split_for_compaction,
};
use crate::RuntimeError;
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
    let history = [first, covered_through, summary.clone(), recent.clone()];
    let projected = covered_summary_projection(&history);
    assert_eq!(
        projected.iter().map(Message::id).collect::<Vec<_>>(),
        vec![summary.id(), recent.id()]
    );

    let stale = text_message("stale summary").with_covered_up_to(MessageId::new());
    let history = vec![recent, stale];
    assert_eq!(covered_summary_projection(&history), history);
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
                tools: Arc::default(),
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
            tools: Arc::default(),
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
    let output = format!("{}decisive fact", "x".repeat(20_000));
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
    assert!(
        text.ends_with("decisive fact"),
        "the end of a long result survives"
    );
    assert!(text.contains("characters omitted"));
}

#[tokio::test]
async fn a_catalogue_only_model_gets_its_listed_limits_not_the_unknown_default() {
    use crate::{RouteModelDiscovery, RouteModels, Runtime};
    use hull_providers::ProviderModel;

    let directory = tempfile::tempdir().unwrap();
    let data_dir = directory.path();
    crate::initialize_host_provider_routes(data_dir).unwrap();
    let runtime = Runtime::open_local(data_dir).await.unwrap();
    let route_id = RouteId::from("anthropic_subscription_oauth");
    let receipt = crate::auth::begin_auth_receipt(data_dir, route_id.as_str()).unwrap();
    crate::auth::set_credential_async(
        data_dir,
        crate::auth::AuthProvider::Anthropic,
        route_id.as_str(),
        &hull_providers::CredentialRef::from("synthetic-reference"),
        &receipt,
    )
    .await
    .unwrap();
    runtime.refresh_host_provider_routes(data_dir).unwrap();
    let listed = |id: &str, window| ProviderModel {
        id: id.to_owned(),
        display_name: None,
        context_window_tokens: window,
        max_output_tokens: None,
        pricing: None,
        supported_efforts: Vec::new(),
    };
    runtime
        .store_route_models(
            &route_id,
            &RouteModels {
                outcome: RouteModelDiscovery::Complete {
                    models: vec![
                        listed("catalogue-only-model", Some(200_000)),
                        listed("no-window-model", None),
                    ],
                },
                cached: false,
                authentication_required: false,
                refused: false,
            },
        )
        .await
        .unwrap();
    let route = |model: &str| {
        Route::new(
            route_id.clone(),
            ProviderId::from("anthropic"),
            "https://example.invalid",
            model,
            None,
        )
    };

    let limits = runtime
        .route_model_limits(&route("catalogue-only-model"))
        .await;
    assert_eq!(limits, Some((200_000, None)));
    // A prompt that the 32k default would have refused fits the listed window.
    assert!(
        !super::CompactionLimits::new(limits, None)
            .budget(33_000)
            .needs_compaction
    );
    assert!(
        super::CompactionLimits::new(None, None)
            .budget(33_000)
            .needs_compaction
    );
    assert_eq!(
        runtime.route_model_limits(&route("no-window-model")).await,
        None
    );
    assert_eq!(runtime.route_model_limits(&route("absent")).await, None);
    runtime.shutdown(crate::ShutdownMode::Drain).await.unwrap();
}
