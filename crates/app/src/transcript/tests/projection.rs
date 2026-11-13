use super::*;

#[test]
fn typed_hook_notes_are_visible_without_tool_pairing() {
    let note = Message::new(
        MessageId::new(),
        Role::HookNote,
        vec![ContentBlock::Text {
            text: "PreToolUse: policy gate denied the write".to_owned(),
        }],
    );

    assert!(transcript_message_for_display(&note).is_some());
    assert_eq!(
        transcript_display_message(&note),
        Some((
            "Hook",
            "PreToolUse: policy gate denied the write".to_owned()
        ))
    );
}

#[test]
fn lifecycle_hook_bookkeeping_is_hidden_but_failures_remain_visible() {
    for text in [
        "SessionStart: started (user #0)",
        "SessionStart: completed (0 handler(s))",
        "UserPromptSubmit: accepted",
        "UserPromptSubmit: completed",
    ] {
        let note = Message::new(
            MessageId::new(),
            Role::HookNote,
            vec![ContentBlock::Text {
                text: text.to_owned(),
            }],
        );
        assert!(transcript_message_for_display(&note).is_none());
    }
    let failure = Message::new(
        MessageId::new(),
        Role::HookNote,
        vec![ContentBlock::Text {
            text: "UserPromptSubmit: hook process did not exit successfully".to_owned(),
        }],
    );
    assert!(transcript_message_for_display(&failure).is_some());
}

#[test]
fn paired_pre_tool_use_failure_remains_visible_as_safe_diagnostic() {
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
    let display_message = transcript_message_for_display(&result)
        .expect("failed result remains in the transcript projection");
    let visible_message =
        transcript_message_without_paired_results(display_message.as_ref(), run, &pairs)
            .expect("paired tool failure remains visible in the collapsed transcript");
    assert_eq!(
        transcript_display_message(&visible_message),
        Some(("Hook", "Invalid JSON output".to_owned()))
    );
}

#[test]
fn internal_context_displays_only_its_safe_summary() {
    let message = Message::new(
        MessageId::new(),
        Role::User,
        vec![ContentBlock::Text {
            text: "UNTRUSTED Inbox question {private payload}".into(),
        }],
    )
    .with_display_text("Away: reviewing a question from Le\u{202e}ad in Garden.\n".into());
    assert_eq!(
        transcript_display_message(&message),
        Some((
            "You",
            "Away: reviewing a question from Lead in Garden.".to_owned()
        ))
    );
    assert!(
        matches!(message.content(), [ContentBlock::Text { text }] if text.contains("private payload"))
    );
}

#[test]
fn relayed_seat_messages_show_their_sender_and_never_unsafe_text() {
    let relayed = |label: &str| {
        Message::new(
            MessageId::new(),
            Role::User,
            vec![ContentBlock::Text {
                text: "Message from Lead on Hull:\n\nDone".to_owned(),
            }],
        )
        .with_sender_label(label.to_owned())
    };
    let typed = Message::new(
        MessageId::new(),
        Role::User,
        vec![ContentBlock::Text {
            text: "hello".to_owned(),
        }],
    );

    assert_eq!(
        sender_display_label(&relayed("Lead")).as_deref(),
        Some("Lead")
    );
    assert_eq!(sender_display_label(&typed), None);
    assert_eq!(
        sender_display_label(&relayed("Le\u{202e}ad\n")).as_deref(),
        Some("Lead")
    );
    assert_eq!(
        sender_display_label(&relayed(
            "\u{202e}\n\u{061c}\u{200e}\u{200f}\u{2066}\u{2069}"
        )),
        None
    );
    assert_eq!(
        sender_display_label(&relayed("L\u{200f}e\u{2067}a\u{061c}d")).as_deref(),
        Some("Lead")
    );
    let long = sender_display_label(&relayed(&"x".repeat(200))).expect("a long label is kept");
    assert!(long.chars().count() <= 41, "long label is bounded: {long}");
}
