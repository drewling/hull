use super::{
    CompactionLimits, CountRequest, InputSize, ModelLimits, SplitRequest, count_request_input,
    covered_summary_projection, covered_through, include_complete_tool_groups,
    shorten_tool_outputs, split_for_compaction,
};
use crate::RuntimeError;
use futures_util::stream;
use hull_core::{
    ContentBlock, Message, MessageId, MessagePathContext, ProjectFolders, Role, ToolCall,
    ToolOutcome, ToolResult,
};
use hull_providers::{
    Provider, ProviderError, ProviderEvent, ProviderFuture, ProviderId, ProviderModel,
    ProviderRequest, ProviderStream, Route, RouteId,
};
use serde_json::json;
use std::{path::PathBuf, sync::Arc};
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

fn listed_model(
    id: &str,
    context_window_tokens: Option<u32>,
    max_output_tokens: Option<u32>,
) -> ProviderModel {
    ProviderModel {
        id: id.into(),
        display_name: None,
        context_window_tokens,
        max_output_tokens,
        pricing: None,
        supported_efforts: Vec::new(),
        accepts_images: None,
    }
}

#[test]
fn account_limits_apply_only_to_the_selected_model() {
    let selected = "gpt-6.3-astra";
    let selected_model = listed_model(selected, Some(272_000), Some(64_000));
    let limits = super::resolve_model_limits(selected, Some(&selected_model)).unwrap();
    assert_eq!(limits.context_window, 272_000);
    assert_eq!(limits.max_output, Some(64_000));

    let changed_model = listed_model(selected, Some(500_000), Some(32_000));
    let changed = super::resolve_model_limits(selected, Some(&changed_model)).unwrap();
    assert_eq!(changed.context_window, 500_000);
    assert_eq!(changed.max_output, Some(32_000));
}

#[test]
fn missing_or_zero_catalog_limits_do_not_replace_the_bundled_limits() {
    let selected = "gpt-6.3-astra";
    let missing =
        super::resolve_model_limits(selected, Some(&listed_model(selected, None, None))).unwrap();
    assert_eq!(missing.context_window, 1_050_000);
    assert_eq!(missing.max_output, Some(128_000));

    // Model-list parsing turns zero provider limits into None, and this guard keeps a corrupt
    // saved record from making the resolved capacity zero.
    let zero =
        super::resolve_model_limits(selected, Some(&listed_model(selected, Some(0), Some(0))))
            .unwrap();
    assert_eq!(zero, missing);
}

fn text_message(text: &str) -> Message {
    Message::from_text(Role::User, text.to_owned())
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

#[test]
fn summary_source_omits_opaque_reasoning_and_message_only_notes() {
    let call = ToolCall::new(
        hull_core::ToolCallId::new(),
        "shell",
        json!({"command": "pwd"}),
    )
    .unwrap()
    .with_provider_reasoning(vec![json!({"opaque_reasoning": "z".repeat(800_000)})]);
    let message = Message::new(
        MessageId::new(),
        Role::Assistant,
        vec![ContentBlock::ToolCall(call)],
    )
    .with_sender_label("Useful sender".into())
    .with_display_text("display-only private wording".into())
    .with_reasoning_summary("reasoning-only private wording")
    .with_path_context(MessagePathContext {
        folders: ProjectFolders::new(PathBuf::from("/summary-private-path"), Vec::new()),
        working_directory: PathBuf::from("/summary-private-path"),
    });

    let live = ProviderRequest::new(count_route(), vec![message.clone()], Arc::default(), None);
    assert!(super::estimated_tokens(&live, 0) < 100);
    let request = super::build_summary_request(&[message], &[], None).unwrap();
    let ContentBlock::Text { text } = &request[1].content()[0] else {
        panic!("summary source text");
    };

    assert!(text.contains("Useful sender"));
    assert!(text.contains("command"));
    assert!(!text.contains("opaque_reasoning"));
    assert!(!text.contains("display-only private wording"));
    assert!(!text.contains("reasoning-only private wording"));
    assert!(!text.contains("summary-private-path"));
}

#[test]
fn summarizing_a_summary_again_keeps_the_messages_it_left_out() {
    let (covered, recent) = (text_message("covered"), text_message("recent"));
    let first = text_message("summary").with_covered_up_to(covered.id());
    let boundary = covered_through(std::slice::from_ref(&first), &Default::default()).unwrap();
    let second = text_message("second summary").with_covered_up_to(boundary);
    let projected = [covered, recent.clone(), first, second.clone()];
    assert_eq!(
        covered_summary_projection(&projected).into_owned(),
        [second.clone(), recent.clone()]
    );
    // A reload starts at the newest boundary, so the first summary's own marker is missing.
    assert_eq!(
        covered_summary_projection(&projected[1..]).len(),
        3,
        "a summary without its marker changes nothing"
    );
    let boundary = text_message("later");
    let newest = text_message("newest").with_covered_up_to(boundary.id());
    let reloaded = [
        boundary,
        projected[2].clone(),
        recent.clone(),
        newest.clone(),
    ];
    assert_eq!(
        covered_summary_projection(&reloaded).into_owned(),
        [newest, recent]
    );
}

#[test]
fn a_small_model_keeps_room_for_input() {
    for (window, output) in [(16_384, 8_192), (16_384, 16_384), (8_192, 4_096)] {
        let limits = CompactionLimits::new(
            Some(ModelLimits {
                context_window: window,
                max_output: Some(output),
            }),
            None,
        );
        assert!(limits.input_limit() >= window / 4, "{window} {output}");
        assert!(limits.recent_target <= window / 4, "{window} {output}");
        let summary = limits.summary_input_limit();
        assert!(summary >= limits.input_limit(), "{window} {output}");
        assert!(
            summary + limits.summary_output <= window,
            "{window} {output}"
        );
    }
}

#[test]
fn the_summary_budget_scales_with_the_window_within_the_output_limit() {
    for (window, output, summary) in [
        (32_000, 32_000, 4_000),
        (272_000, 128_000, 17_000),
        (1_000_000, 32_000, 32_000),
        (1_000_000, 128_000, 62_500),
    ] {
        for configured in [None, Some(8_192)] {
            let limits = CompactionLimits::new(
                Some(ModelLimits {
                    context_window: window,
                    max_output: Some(output),
                }),
                configured,
            );
            assert_eq!(limits.summary_output, summary, "{window}");
            // The summary never takes more than half the room for input, and its request fits.
            assert!(limits.kept_limit() >= limits.input_limit() / 2, "{window}");
            assert!(
                limits.summary_input_limit() + limits.summary_output <= window,
                "{window} {configured:?}"
            );
        }
    }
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
            // Larger than the target: the fixed prompt must not use up the room for recent messages.
            protected_context: vec![text_message(&"system".repeat(20))],
            history,
            recent_token_target: 24,
            max_tokens: 1_000,
            force_prefix: false,
        },
        CancellationToken::new(),
    )
    .await
    .expect("count succeeds");

    assert_eq!(split.1.len(), 2);
    assert_eq!(split.0.len(), 6);

    // Everything fits: no prefix unless a reported size the count cannot see forces one.
    for (force_prefix, prefix_len) in [(false, 0), (true, 1)] {
        let history = (0..3)
            .map(|index| text_message(&format!("m{index}")))
            .collect();
        let split = split_for_compaction(
            SplitRequest {
                count: CountRequest {
                    adapter: Arc::new(CountingProvider { started: None }),
                    route: count_route(),
                    messages: Vec::new(),
                    tools: Arc::default(),
                    max_output_tokens: None,
                    effort: None,
                    images: Vec::new(),
                },
                protected_context: Vec::new(),
                history,
                recent_token_target: 1_000,
                max_tokens: 1_000,
                force_prefix,
            },
            CancellationToken::new(),
        )
        .await
        .unwrap();
        assert_eq!((split.0.len(), split.1.len()), (prefix_len, 3 - prefix_len));
    }
}

#[test]
fn a_summary_never_parts_side_messages_from_the_result_they_were_saved_before() {
    let call = ToolCall::new(hull_core::ToolCallId::new(), "shell", json!({})).unwrap();
    let id = call.id();
    let of = |role, block| Message::new(MessageId::new(), role, vec![block]);
    let messages = [
        text_message("request"),
        of(Role::Assistant, ContentBlock::ToolCall(call)),
        of(
            Role::Tool,
            ContentBlock::ToolResult(ToolResult::new(
                id,
                ToolOutcome::Success {
                    content: Vec::new(),
                },
            )),
        ),
        text_message("side question"),
        Message::from_text(Role::Assistant, "side reply").as_side_reply(),
        text_message("reminder"),
    ];
    for split in 2..messages.len() {
        assert_eq!(include_complete_tool_groups(&messages, split), 1, "{split}");
    }
    let unsaved = [messages[5].id()].into();
    assert_eq!(covered_through(&messages, &unsaved), Some(messages[2].id()));
    // With no result before them they are the newest saved messages.
    assert_eq!(
        covered_through(&[messages[3].clone(), messages[4].clone()], &unsaved),
        Some(messages[4].id())
    );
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
    shorten_tool_outputs(&mut messages);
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
async fn instruction_budget_names_only_files_and_excludes_skill_index() {
    use crate::prompt_context::{
        PromptContextLayer, PromptLayerKind, TokenMeasurement, instruction_budget_error,
    };
    let layers =
        [Some("AGENTS.md"), None, Some("sub/CLAUDE.md")].map(|source| PromptContextLayer {
            kind: if source.is_some() {
                PromptLayerKind::ProjectInstructions
            } else {
                PromptLayerKind::Skills
            },
            source: source.map(Into::into),
            content: "12345".into(),
            truncated: false,
            token_measurement: TokenMeasurement::Unavailable {
                reason: String::new(),
            },
        });
    let count = CountRequest {
        adapter: Arc::new(CountingProvider { started: None }),
        route: count_route(),
        messages: Vec::new(),
        tools: Arc::default(),
        max_output_tokens: None,
        effort: None,
        images: Vec::new(),
    };
    assert!(
        instruction_budget_error(layers.to_vec(), count.clone(), 10, CancellationToken::new())
            .await
            .is_none()
    );
    let error = instruction_budget_error(layers.into(), count, 9, CancellationToken::new())
        .await
        .unwrap();
    assert!(
        matches!(error, RuntimeError::InstructionsExceedBudget { files, tokens: 10, .. } if files == "AGENTS.md, sub/CLAUDE.md")
    );
}

#[test]
fn tool_rounds_use_reported_input_plus_growth_when_counting_is_unavailable() {
    let limits = CompactionLimits::new(
        Some(ModelLimits {
            context_window: 272_000,
            max_output: Some(128_000),
        }),
        None,
    );
    assert_eq!(limits.compaction_target(90), 244_800);
    assert_eq!(limits.summary_input_limit(), 221_000);
    let previous = Some((125_000, 92_000));
    let mut size = InputSize {
        tokens: 150_000,
        counted: false,
    };
    assert_eq!(size.prompt_tokens(previous), 117_000);
    assert_eq!(size.prompt_tokens(None), 150_000);
    size.counted = true;
    assert_eq!(size.prompt_tokens(previous), 150_000);
    size.counted = false;
    size.tokens = 300_000;
    assert!(size.prompt_tokens(previous) > limits.input_limit());
}

#[test]
fn large_models_use_the_window_less_requested_output() {
    let limits = CompactionLimits::new(
        Some(ModelLimits {
            context_window: 1_000_000,
            max_output: Some(128_000),
        }),
        Some(128_000),
    );
    assert_eq!(limits.compaction_target(90), 872_000);
    assert_eq!(limits.compaction_target(80), 800_000);
    let uncapped = CompactionLimits {
        request_output: None,
        ..limits
    };
    assert_eq!(uncapped.compaction_target(90), 900_000);
    assert_eq!(limits.recent_target, 32_000);
}

#[tokio::test]
async fn split_reserves_space_for_a_summary_under_the_soft_target() {
    let history = (0..8)
        .map(|index| text_message(&format!("message-{index}")))
        .collect::<Vec<_>>();
    let split = split_for_compaction(
        SplitRequest {
            count: CountRequest {
                adapter: Arc::new(CountingProvider { started: None }),
                route: count_route(),
                messages: Vec::new(),
                tools: Arc::default(),
                max_output_tokens: None,
                effort: None,
                images: Vec::new(),
            },
            protected_context: vec![text_message(&"fixed".repeat(10))],
            history,
            recent_token_target: 100,
            max_tokens: 16,
            force_prefix: true,
        },
        CancellationToken::new(),
    )
    .await
    .unwrap();
    assert!(!split.0.is_empty());
    assert!(split.1.is_empty());
}

#[tokio::test]
async fn count_and_summary_use_the_same_visible_skill_projection() {
    let skill = |body: &str| {
        let call = ToolCall::new(
            hull_core::ToolCallId::new(),
            "skill",
            json!({"name":"design"}),
        )
        .unwrap();
        vec![
            Message::new(
                MessageId::new(),
                Role::Assistant,
                vec![ContentBlock::ToolCall(call.clone())],
            ),
            Message::new(
                MessageId::new(),
                Role::Tool,
                vec![ContentBlock::ToolResult(ToolResult::new(
                    call.id(),
                    ToolOutcome::Success {
                        content: vec![ContentBlock::Text {
                            text: body.to_owned(),
                        }],
                    },
                ))],
            ),
        ]
    };
    let mut history = skill("complete skill instructions");
    history.extend(skill("complete skill instructions"));
    let request = CountRequest {
        adapter: Arc::new(CountingProvider { started: None }),
        route: count_route(),
        messages: history.clone(),
        tools: Arc::default(),
        max_output_tokens: None,
        effort: None,
        images: Vec::new(),
    };
    let fast = request.clone().into_request(None);
    let (_, counted) = super::count_outbound_request(request, None, CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(fast.messages(), counted.messages());
    let sent = format!("{:?}", counted.messages());
    assert_eq!(sent.matches("complete skill instructions").count(), 1);
    assert!(sent.contains("Identical skill instructions"));
    let summary = super::build_summary_request(&history, &[], None).unwrap();
    let text = format!("{:?}", summary);
    assert_eq!(text.matches("complete skill instructions").count(), 1);
    assert!(text.contains("Identical skill instructions"));
    let prefix = super::build_summary_request(&history[..2], &[], None).unwrap();
    let text = format!("{:?}", prefix);
    assert_eq!(text.matches("complete skill instructions").count(), 1);
    assert!(!text.contains("Identical skill instructions"));
}

#[test]
fn preflight_checks_both_current_input_and_reported_usage() {
    use super::{ReportedRequest, has_ample_room, new_input_upper_bound};
    assert!(has_ample_room(None, 100, 1, 0, 500));
    assert!(!has_ample_room(None, 200, 1, 0, 500));
    assert!(has_ample_room(Some(800), 200, 1, 199, 1_000));
    assert!(!has_ample_room(Some(800), 200, 1, 200, 1_000));
    assert!(!has_ample_room(Some(100), 1_000, 1, 100, 1_000));

    let current = Message::from_text(Role::User, "four");
    let result = Message::new(
        MessageId::new(),
        Role::Tool,
        vec![ContentBlock::ToolResult(ToolResult::new(
            hull_core::ToolCallId::new(),
            ToolOutcome::Success {
                content: vec![ContentBlock::Text {
                    text: "four".into(),
                }],
            },
        ))],
    );
    assert_eq!(
        new_input_upper_bound(
            &[current.clone(), result.clone()],
            &[],
            &ReportedRequest::default()
        ),
        72,
        "current text and same-turn tool output both include framing"
    );
    let tool = hull_core::ToolSchema {
        name: "tool".into(),
        version: 1,
        schema: serde_json::json!({}),
        schema_hash: hull_core::ContentHash::sha256(b"{}"),
    };
    let mut reported = ReportedRequest {
        messages: [current.id()].into(),
        ..Default::default()
    };
    let messages = [current, result];
    let tools = [tool];
    assert_eq!(new_input_upper_bound(&messages, &tools, &reported), 42);
    reported.tools = tools.clone().into();
    assert_eq!(new_input_upper_bound(&messages, &tools, &reported), 36);
    let artifact = hull_core::ArtifactRef {
        path: hull_core::ProjectRelativePath::new("attachments/screen").unwrap(),
        content_hash: hull_core::ContentHash::sha256(b"screen"),
        media_type: Some("image/png".into()),
    };
    let image = ContentBlock::Image {
        artifact: artifact.clone(),
    };
    let file = ContentBlock::File {
        artifact,
        name: "report.pdf".into(),
    };
    let bound = |block| {
        new_input_upper_bound(
            &[Message::new(MessageId::new(), Role::User, vec![block])],
            &[],
            &ReportedRequest::default(),
        )
    };
    assert_eq!(bound(image), 30_032);
    assert_eq!(bound(file), u32::MAX);
}
