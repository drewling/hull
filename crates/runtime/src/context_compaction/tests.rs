use super::{
    CompactionLimits, ModelLimits, RequestParts, SplitRequest, covered_summary_projection,
    covered_through, include_complete_tool_groups, shorten_tool_outputs, split_for_compaction,
};
use crate::RuntimeError;
use futures_util::stream;
use hull_core::{
    ContentBlock, Message, MessageId, MessagePathContext, ProjectFolders, Role, ToolCall,
    ToolOutcome, ToolResult, ToolSchema,
};
use hull_providers::{
    Provider, ProviderError, ProviderEvent, ProviderFuture, ProviderId, ProviderModel,
    ProviderRequest, ProviderStream, Route, RouteId,
};
use serde_json::json;
use std::{path::PathBuf, sync::Arc};
use tokio_util::sync::CancellationToken;

struct SilentProvider;

impl Provider for SilentProvider {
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

fn parts(messages: Vec<Message>) -> RequestParts {
    RequestParts {
        adapter: Arc::new(SilentProvider),
        route: count_route(),
        messages,
        tools: Arc::default(),
        max_output_tokens: None,
        effort: None,
        images: Vec::new(),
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
        speeds: Vec::new(),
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

    assert!(parts(vec![message.clone()]).estimated_tokens() < 100);
    let request = super::build_summary_request(&[message], &[], "").unwrap();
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

#[test]
fn split_keeps_recent_history_under_target() {
    let history = (0..8)
        .map(|index| text_message(&format!("message-{index}")))
        .collect::<Vec<_>>();
    let split = split_for_compaction(SplitRequest {
        parts: parts(Vec::new()),
        // Larger than the target: the fixed prompt must not use up the room for recent messages.
        protected_context: vec![text_message(&"system".repeat(20))],
        history,
        recent_token_target: 4,
        max_tokens: 1_000,
        force_prefix: false,
    });
    assert_eq!((split.0.len(), split.1.len()), (6, 2));

    // Everything fits: no prefix unless a reported size the estimate cannot see forces one.
    for (force_prefix, prefix_len) in [(false, 0), (true, 1)] {
        let history = (0..3)
            .map(|index| text_message(&format!("m{index}")))
            .collect();
        let split = split_for_compaction(SplitRequest {
            parts: parts(Vec::new()),
            protected_context: Vec::new(),
            history,
            recent_token_target: 1_000,
            max_tokens: 1_000,
            force_prefix,
        });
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

#[test]
fn instruction_budget_names_only_files_and_excludes_skill_index() {
    use crate::prompt_context::{
        PromptContextLayer, PromptLayerKind, TokenMeasurement, instruction_budget_error,
    };
    let layers =
        [Some("AGENTS.md"), None, Some("sub/CLAUDE.md")].map(|source| PromptContextLayer {
            prompt: None,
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
    let parts = parts(Vec::new());
    assert!(instruction_budget_error(layers.to_vec(), &parts, 2).is_none());
    let error = instruction_budget_error(layers.into(), &parts, 1).unwrap();
    assert!(
        matches!(error, RuntimeError::InstructionsExceedBudget { files, tokens: 2, .. } if files == "AGENTS.md, sub/CLAUDE.md")
    );
}

#[test]
fn a_reported_size_counts_only_what_came_after_the_reply() {
    let artifact = hull_core::ArtifactRef {
        path: hull_core::ProjectRelativePath::new("attachments/screen").unwrap(),
        content_hash: hull_core::ContentHash::sha256(b"screen"),
        media_type: Some("image/png".into()),
    };
    let mut png = std::io::Cursor::new(Vec::new());
    image::DynamicImage::new_rgb8(1_120, 560)
        .write_to(&mut png, image::ImageFormat::Png)
        .unwrap();
    let mut request = parts(vec![
        text_message(&"x".repeat(4_000)),
        Message::from_text(Role::Assistant, "reply"),
        Message::new(
            MessageId::new(),
            Role::User,
            vec![ContentBlock::Image {
                artifact: artifact.clone(),
            }],
        ),
        text_message("four"),
    ]);
    request.images = vec![(artifact, png.into_inner().into())];

    // 40 by 20 patches of 28 pixels, plus one token of text.
    assert_eq!(request.prompt_tokens(Some(50_000), Some(0)), 50_801);
    // Nothing reported: everything counts.
    assert_eq!(request.prompt_tokens(None, None), 1_000 + 1 + 800 + 1);
}

#[test]
fn changed_tool_schema_is_added_to_a_reported_context() {
    let old = ToolSchema {
        name: "old".into(),
        version: 1,
        schema_hash: hull_core::ContentHash::sha256(b"old"),
        schema: serde_json::json!({"type":"object"}),
    };
    let current = ToolSchema {
        name: "current".into(),
        version: 1,
        schema_hash: hull_core::ContentHash::sha256(b"current"),
        schema: serde_json::json!({"type":"object","description":"x".repeat(400)}),
    };
    let mut request = parts(vec![Message::from_text(Role::Assistant, "reply")]);
    request.tools = Arc::from([current]);
    let old_tokens = super::tool_tokens(&[old]);

    assert_eq!(
        request.prompt_tokens(Some(900), Some(old_tokens)),
        900 - old_tokens + super::tool_tokens(&request.tools),
    );
}

/// A reading taken while twenty screenshots were in the turn being answered counts ten that the
/// next turn leaves out.
#[test]
fn the_reading_no_longer_counts_images_left_out_since() {
    let image = ContentBlock::Image {
        artifact: hull_core::ArtifactRef {
            path: hull_core::ProjectRelativePath::new("attachments/shot").unwrap(),
            content_hash: hull_core::ContentHash::sha256(b"shot"),
            media_type: Some("image/png".into()),
        },
    };
    let line = ContentBlock::Text {
        text: format!("{}tool) left out.]", crate::request_images::LEFT_OUT),
    };
    let asked = |blocks| Message::new(MessageId::new(), Role::User, blocks);
    let mut shots = vec![line; 10];
    shots.extend(vec![image; 10]);
    let history = vec![
        asked(shots),
        Message::from_text(Role::Assistant, "seen"),
        asked(Vec::new()),
    ];
    assert!(parts(history.clone()).prompt_tokens(Some(50_000), Some(0)) < 40_000);
    // A reading from a later reply was taken with them already gone.
    let mut later = history;
    later.push(Message::from_text(Role::Assistant, "again"));
    assert_eq!(parts(later).prompt_tokens(Some(50_000), Some(0)), 50_000);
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

#[test]
fn split_reserves_space_for_a_summary_under_the_soft_target() {
    let history = (0..8)
        .map(|index| text_message(&format!("message-{index}")))
        .collect::<Vec<_>>();
    let split = split_for_compaction(SplitRequest {
        parts: parts(Vec::new()),
        protected_context: vec![text_message(&"fixed".repeat(20))],
        history,
        recent_token_target: 100,
        max_tokens: 16,
        force_prefix: true,
    });
    assert!(!split.0.is_empty());
    assert!(split.1.is_empty());
}

#[test]
fn requests_and_summaries_use_the_same_visible_skill_projection() {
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
    let sent = parts(history.clone()).into_request(None);
    let sent = format!("{:?}", sent.messages());
    assert_eq!(sent.matches("complete skill instructions").count(), 1);
    assert!(sent.contains("Identical skill instructions"));
    let summary = super::build_summary_request(&history, &[], "").unwrap();
    let text = format!("{:?}", summary);
    assert_eq!(text.matches("complete skill instructions").count(), 1);
    assert!(text.contains("Identical skill instructions"));
    let prefix = super::build_summary_request(&history[..2], &[], "").unwrap();
    let text = format!("{:?}", prefix);
    assert_eq!(text.matches("complete skill instructions").count(), 1);
    assert!(!text.contains("Identical skill instructions"));
}
