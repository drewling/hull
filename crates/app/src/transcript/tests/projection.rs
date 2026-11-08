use super::*;

#[test]
fn transcript_pages_deduplicate_config_warnings_per_seat_without_hiding_hook_events() {
    let run = RunId::new();
    let other_run = RunId::new();
    let repeated = "Hook configuration diagnostic from project hooks.json: unsupported SessionStart matcher was ignored";
    let other_diagnostic =
        "Hook configuration diagnostic from user hooks.json: invalid command was ignored";
    let page_duplicate =
        "Hook configuration diagnostic from user hooks.json: unsupported event was ignored";
    let hook_event = "Hook diagnostic from project hooks.json: command failed";
    let existing_rows = vec![TranscriptRow {
        run: other_run,
        kind: TranscriptRowKind::Block(transcript_block(1, repeated)),
    }];

    let existing_messages = existing_rows
        .iter()
        .filter_map(|row| match &row.kind {
            TranscriptRowKind::Prompt { .. } => None,
            TranscriptRowKind::Block(block) => Some(&block.message),
        })
        .collect::<Vec<_>>();
    let page = transcript_blocks_without_repeated_hook_configuration_diagnostics(
        existing_messages,
        vec![
            transcript_block(2, repeated),
            transcript_block(3, repeated),
            transcript_block(4, other_diagnostic),
            transcript_block(5, page_duplicate),
            transcript_block(6, page_duplicate),
            transcript_block(7, hook_event),
            transcript_block(8, hook_event),
        ],
    );
    let visible = page
        .iter()
        .map(|block| message_text(&block.message))
        .collect::<Vec<_>>();
    assert_eq!(
        visible,
        vec![
            other_diagnostic.to_owned(),
            page_duplicate.to_owned(),
            hook_event.to_owned(),
            hook_event.to_owned(),
        ]
    );

    let loaded_rows = existing_rows
        .into_iter()
        .chain(page.into_iter().map(|block| TranscriptRow {
            run,
            kind: TranscriptRowKind::Block(block),
        }))
        .collect::<Vec<_>>();
    let loaded_messages = loaded_rows
        .iter()
        .filter_map(|row| match &row.kind {
            TranscriptRowKind::Prompt { .. } => None,
            TranscriptRowKind::Block(block) => Some(&block.message),
        })
        .collect::<Vec<_>>();
    let next_page = transcript_blocks_without_repeated_hook_configuration_diagnostics(
        loaded_messages,
        vec![transcript_block(9, repeated)],
    );
    assert_eq!(next_page, Vec::new());
}

#[test]
#[allow(
    clippy::too_many_lines,
    reason = "Covers hidden lifecycle and diagnostic rows, paired hook results, generic Result labels, and unchanged source data."
)]
fn transcript_projection_hides_hook_internal_rows_and_preserves_paired_results() {
    let hook_call_id = ToolCallId::new();
    let hook_call = Message::new(
        MessageId::new(),
        Role::Assistant,
        vec![ContentBlock::ToolCall(
            ToolCall::new(
                hook_call_id,
                "hull_hook.SessionStart",
                serde_json::json!({}),
            )
            .expect("hook tool name is not empty"),
        )],
    );
    let mut hook_block = transcript_block(1, "");
    hook_block.message = hook_call.clone();
    let rows = vec![TranscriptRow {
        run: RunId::new(),
        kind: TranscriptRowKind::Block(hook_block),
    }];
    let hook_call_ids = transcript_hook_call_ids(&rows);
    assert!(hook_call_ids.contains(&hook_call_id));

    let system_prompt = Message::new(
        MessageId::new(),
        Role::System,
        vec![ContentBlock::Text {
            text: "Avoid irreversible harm outside the project and think twice before anything that cannot be undone.".to_owned(),
        }],
    );
    let hook_label = Message::new(
        MessageId::new(),
        Role::System,
        vec![ContentBlock::Text {
            text: "hull_hook.SessionStartComplete: 1 handler(s)".to_owned(),
        }],
    );
    let system_notice = Message::new(
        MessageId::new(),
        Role::System,
        vec![ContentBlock::Text {
            text: "Work was denied because the seat is unavailable.".to_owned(),
        }],
    );
    let hook_result = Message::new(
        MessageId::new(),
        Role::Tool,
        vec![ContentBlock::ToolResult(ToolResult::new(
            hook_call_id,
            None,
            ToolOutcome::Success {
                content: vec![ContentBlock::Text {
                    text: "stdout:\nPolicy inspected the file at https://secrets.example/path\nstderr:\n".to_owned(),
                }],
            },
        ))],
    );
    let empty_hook_result = Message::new(
        MessageId::new(),
        Role::Tool,
        vec![ContentBlock::ToolResult(ToolResult::new(
            hook_call_id,
            None,
            ToolOutcome::Success {
                content: vec![ContentBlock::Text {
                    text: "stdout:\n\nstderr:\n".to_owned(),
                }],
            },
        ))],
    );
    let hook_error_output = Message::new(
        MessageId::new(),
        Role::Tool,
        vec![ContentBlock::ToolResult(ToolResult::new(
            hook_call_id,
            None,
            ToolOutcome::Error {
                code: "process_exit_2".to_owned(),
                message: "exit_status: Some(2)\nstdout:\nuseful stdout detail\nstderr:\nuseful stderr detail".to_owned(),
            },
        ))],
    );
    let hook_denial = Message::new(
        MessageId::new(),
        Role::Tool,
        vec![ContentBlock::ToolResult(ToolResult::new(
            hook_call_id,
            None,
            ToolOutcome::Denied {
                reason: "Policy gate blocked this write at https://policy.example/rules".to_owned(),
            },
        ))],
    );
    let hook_diagnostic = Message::new(
        MessageId::new(),
        Role::System,
        vec![ContentBlock::Text {
            text: "Hook diagnostic from project hooks.json: PreToolUse hook 'policy gate' failed (exit 1)".to_owned(),
        }],
    );
    let hook_configuration_diagnostic = Message::new(
        MessageId::new(),
        Role::System,
        vec![ContentBlock::Text {
            text: "Hook configuration diagnostic from project hooks.json: PreToolUse hook 'policy gate' is invalid".to_owned(),
        }],
    );
    let summary = Message::new(
        MessageId::new(),
        Role::System,
        vec![ContentBlock::Text {
            text: "Saved context summary".to_owned(),
        }],
    )
    .with_covered_up_to(MessageId::new());
    let denial = Message::new(
        MessageId::new(),
        Role::Tool,
        vec![ContentBlock::ToolResult(ToolResult::new(
            ToolCallId::new(),
            None,
            ToolOutcome::Denied {
                reason: "The user-visible action was blocked".to_owned(),
            },
        ))],
    );
    let output = Message::new(
        MessageId::new(),
        Role::Tool,
        vec![ContentBlock::ToolResult(ToolResult::new(
            ToolCallId::new(),
            None,
            ToolOutcome::Success {
                content: vec![ContentBlock::Text {
                    text: "User-visible tool output".to_owned(),
                }],
            },
        ))],
    );

    assert!(transcript_message_for_display(&system_prompt, &hook_call_ids).is_none());
    assert!(transcript_message_for_display(&hook_call, &hook_call_ids).is_none());
    assert!(transcript_message_for_display(&hook_result, &hook_call_ids).is_none());
    assert!(transcript_message_for_display(&empty_hook_result, &hook_call_ids).is_none());
    assert!(transcript_message_for_display(&hook_error_output, &hook_call_ids).is_none());
    assert!(transcript_message_for_display(&hook_denial, &hook_call_ids).is_none());
    assert!(transcript_message_for_display(&hook_label, &hook_call_ids).is_none());
    assert!(transcript_message_for_display(&hook_diagnostic, &hook_call_ids).is_none());
    assert!(
        transcript_message_for_display(&hook_configuration_diagnostic, &hook_call_ids).is_none()
    );
    assert!(transcript_message_for_display(&system_notice, &hook_call_ids).is_some());
    assert!(transcript_message_for_display(&summary, &hook_call_ids).is_some());
    assert!(transcript_message_for_display(&denial, &hook_call_ids).is_some());
    assert!(transcript_message_for_display(&output, &hook_call_ids).is_some());
    assert_eq!(rows[0].message(), &hook_call);
    assert!(message_text(&system_prompt).starts_with("Avoid irreversible harm"));
    assert_eq!(
        tool_call_card_name("hull_hook.PreToolUse", None),
        ("Result".to_owned(), None)
    );
    assert_eq!(tool_call_card_name("Read", None), ("Read".to_owned(), None));

    let run = rows[0].run;
    let mut result_block = transcript_block(2, "");
    result_block.message = hook_result.clone();
    let paired_rows = vec![
        rows[0].clone(),
        TranscriptRow {
            run,
            kind: TranscriptRowKind::Block(result_block),
        },
    ];
    let pairs = transcript_tool_pairs(&paired_rows);
    assert!(pairs.results.contains_key(&(run, hook_call_id)));
    assert!(transcript_message_without_paired_results(&hook_result, run, &pairs).is_none());
    let [ContentBlock::ToolResult(hook_result_data)] = hook_result.content() else {
        panic!("hook result fixture contains one tool result");
    };
    let hook_details = hook_tool_result_details_text(Some(hook_result_data));
    assert!(hook_details.contains("[URL redacted]"));
    assert!(!hook_details.contains("secrets.example"));
    let [ContentBlock::ToolResult(denial_data)] = hook_denial.content() else {
        panic!("hook denial fixture contains one tool result");
    };
    assert_eq!(
        tool_call_card_name("hull_hook.PreToolUse", Some(denial_data)),
        ("Tool denied".to_owned(), None)
    );
    let denial_details = hook_tool_result_details_text(Some(denial_data));
    assert!(denial_details.contains("Policy gate blocked this write"));
    assert!(denial_details.contains("[URL redacted]"));
    assert!(!denial_details.contains("policy.example"));

    let mut error_block = transcript_block(3, "");
    error_block.message = hook_error_output.clone();
    let error_rows = vec![
        rows[0].clone(),
        TranscriptRow {
            run,
            kind: TranscriptRowKind::Block(error_block),
        },
    ];
    let error_pairs = transcript_tool_pairs(&error_rows);
    assert!(
        transcript_message_without_paired_results(&hook_error_output, run, &error_pairs).is_none()
    );
    let error_card_details =
        hook_tool_result_details_text(error_pairs.results.get(&(run, hook_call_id)));
    assert!(error_card_details.contains("useful stdout detail"));
    assert!(error_card_details.contains("useful stderr detail"));

    let mut denial_block = transcript_block(4, "");
    denial_block.message = hook_denial.clone();
    let denial_rows = vec![
        rows[0].clone(),
        TranscriptRow {
            run,
            kind: TranscriptRowKind::Block(denial_block),
        },
    ];
    let denial_pairs = transcript_tool_pairs(&denial_rows);
    let denial_card_details =
        hook_tool_result_details_text(denial_pairs.results.get(&(run, hook_call_id)));
    assert!(denial_card_details.contains("Policy gate blocked this write"));
    assert!(denial_card_details.contains("[URL redacted]"));

    let ordinary_details = tool_result_details_text(Some(hook_result_data));
    assert!(ordinary_details.contains("Policy inspected the file at [URL redacted]"));
    assert!(!ordinary_details.contains("secrets.example"));

    let mixed_message = Message::new(
        MessageId::new(),
        Role::Assistant,
        vec![
            ContentBlock::Text {
                text: "Visible assistant text".to_owned(),
            },
            ContentBlock::ToolCall(
                ToolCall::new(hook_call_id, "hull_hook.PreToolUse", serde_json::json!({}))
                    .expect("hook tool name is not empty"),
            ),
        ],
    );
    let display_message = transcript_message_for_display(&mixed_message, &hook_call_ids)
        .expect("ordinary text remains visible when a message also contains a hook call");
    let visible_text = display_message
        .content()
        .iter()
        .filter_map(|block| match block {
            ContentBlock::Text { text } => Some(text.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n");
    assert_eq!(visible_text, "Visible assistant text");
    assert_eq!(display_message.content().len(), 1);
    assert_eq!(mixed_message.content().len(), 2);
}

#[test]
fn paired_pre_tool_use_invalid_json_result_stays_visible_as_safe_hook_diagnostic() {
    let run = RunId::new();
    let call_id = ToolCallId::new();
    let call = Message::new(
        MessageId::new(),
        Role::Assistant,
        vec![ContentBlock::ToolCall(
            ToolCall::new(call_id, "project.write_file", serde_json::json!({}))
                .expect("tool call name is not empty"),
        )],
    );
    let result = Message::new(
        MessageId::new(),
        Role::Tool,
        vec![ContentBlock::ToolResult(ToolResult::new(
            call_id,
            None,
            ToolOutcome::Error {
                code: "hook_failed".to_owned(),
                message: "PreToolUse hook failed: hook process output was not valid JSON; tool was not dispatched"
                    .to_owned(),
            },
        ))],
    );
    let mut call_block = transcript_block(1, "");
    call_block.message = call;
    let mut result_block = transcript_block(2, "");
    result_block.message = result.clone();
    let rows = vec![
        TranscriptRow {
            run,
            kind: TranscriptRowKind::Block(call_block),
        },
        TranscriptRow {
            run,
            kind: TranscriptRowKind::Block(result_block),
        },
    ];
    let pairs = transcript_tool_pairs(&rows);
    assert!(pairs.paired_results.contains(&(run, call_id)));

    let display_message =
        transcript_message_for_display(&result, &std::collections::HashSet::new())
            .expect("failed result remains in the transcript projection");
    let visible_message =
        transcript_message_without_paired_results(display_message.as_ref(), run, &pairs)
            .expect("paired hook failure remains visible in the collapsed transcript");
    assert_eq!(
        transcript_display_message(&visible_message),
        Some(("Hook", "Invalid JSON output".to_owned()))
    );
}
