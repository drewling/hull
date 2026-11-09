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
fn transcript_projection_hides_hook_internals_and_keeps_user_content() {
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

    let hook_result = Message::new(
        MessageId::new(),
        Role::Tool,
        vec![ContentBlock::ToolResult(ToolResult::new(
            hook_call_id,
            None,
            ToolOutcome::Success {
                content: vec![ContentBlock::Text {
                    text: "Sensitive hook output".to_owned(),
                }],
            },
        ))],
    );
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
    let hook_configuration_diagnostic = Message::new(
        MessageId::new(),
        Role::System,
        vec![ContentBlock::Text {
            text: "Hook configuration diagnostic from project hooks.json: PreToolUse hook 'policy gate' is invalid".to_owned(),
        }],
    );
    let user_denial = Message::new(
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

    assert!(transcript_message_for_display(&system_prompt, &hook_call_ids).is_none());
    assert!(transcript_message_for_display(&hook_call, &hook_call_ids).is_none());
    assert!(transcript_message_for_display(&hook_result, &hook_call_ids).is_none());
    assert!(transcript_message_for_display(&hook_label, &hook_call_ids).is_none());
    assert!(
        transcript_message_for_display(&hook_configuration_diagnostic, &hook_call_ids).is_none()
    );
    assert!(transcript_message_for_display(&user_denial, &hook_call_ids).is_some());
    assert!(message_text(&system_prompt).starts_with("Avoid irreversible harm"));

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
        .expect("ordinary text remains visible alongside a hook call");
    assert_eq!(
        message_text(display_message.as_ref()),
        "Visible assistant text"
    );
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
