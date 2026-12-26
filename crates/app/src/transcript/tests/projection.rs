use super::*;

#[test]
fn lifecycle_hook_bookkeeping_is_hidden_but_failures_remain_visible() {
    for text in [
        "SessionStart: started (user #0)",
        "SessionStart: completed (0 handler(s))",
        "UserPromptSubmit: accepted",
        "UserPromptSubmit: completed",
    ] {
        let note = Message::from_text(Role::HookNote, text.to_owned());
        assert!(transcript_message_for_display(&note).is_none());
    }
    let failure = Message::from_text(
        Role::HookNote,
        "UserPromptSubmit: hook process did not exit successfully",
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
    let pairs = transcript_tool_pairs(&rows, &[]);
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
fn relayed_seat_messages_show_their_sender_and_never_unsafe_text() {
    let relayed = |label: &str| {
        Message::from_text(Role::User, "Message from Lead on Hull:\n\nDone")
            .with_sender_label(label.to_owned())
    };
    let typed = Message::from_text(Role::User, "hello");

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
    let long = sender_display_label(&relayed(&"x".repeat(500))).expect("a long label is kept");
    assert!(long.chars().count() <= 201, "long label is bounded: {long}");
}

#[test]
fn relayed_seat_replies_keep_their_line_breaks() {
    let reply = "Message from Lead on Hull:\n\n**Removed:**\n- Writer\n\tScout\u{202e}";
    let message = Message::from_text(Role::User, reply.to_owned())
        .with_sender_label("Lead".to_owned())
        .with_display_text(reply.to_owned());

    assert_eq!(
        transcript_display_message(&message).map(|(_, text)| text),
        Some("Message from Lead on Hull:\n\n**Removed:**\n- Writer\n\tScout".to_owned())
    );
}

#[test]
fn relayed_display_text_omits_the_transport_envelope() {
    let message = Message::from_text(Role::User, "Message from Lead on Hull:\n\nDone")
        .with_sender_label("Lead".to_owned())
        .with_display_text("Done".to_owned());

    assert_eq!(
        transcript_display_message(&message).map(|(_, text)| text),
        Some("Done".to_owned())
    );
}

#[test]
fn relay_body_only_removes_the_leading_transport_envelope() {
    assert_eq!(
        relay_body("Message from Lead on Hull:\n\nDone\n\nMessage from Lead:\n\nStill here"),
        "Done\n\nMessage from Lead:\n\nStill here"
    );
    assert_eq!(relay_body("Message from Lead"), "Message from Lead");
}

#[test]
fn an_inbox_answer_reads_as_its_answer_under_whoever_gave_it() {
    let continuation = |source: &str| {
        Message::from_text(
            Role::User,
            format!(
                "{source} answered your earlier question for this task. Use this structured response to continue the same work:\n{}",
                serde_json::json!({
                    "response": hull_core::DecisionResponsePayload::Choose {
                        value: hull_core::DecisionValue::Text("North".into()),
                    },
                    "selected_option": "North",
                })
            ),
        )
    };
    for (source, role, sender) in [
        ("The user", "You", None),
        (
            "Hull in Away mode",
            "Hull",
            Some("Hull, while you were away"),
        ),
    ] {
        let message = continuation(source);
        assert_eq!(
            transcript_display_message(&message),
            Some((role, "North".to_owned()))
        );
        assert_eq!(sender_display_label(&message).as_deref(), sender);
    }
}
