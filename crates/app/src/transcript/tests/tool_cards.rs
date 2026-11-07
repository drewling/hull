use super::*;

#[test]
fn file_tool_card_preview_omits_repeated_path_and_shows_line_count() {
    let read_id = ToolCallId::new();
    let read = ToolCall::new(
        read_id,
        "project.read_file",
        serde_json::json!({"path":"notes/todo.txt"}),
    )
    .expect("valid file tool call");
    let read_result = ToolResult::new(
        read_id,
        None,
        ToolOutcome::Success {
            content: vec![ContentBlock::Text {
                text: "PRIVATE_CONTENT_MARKER\nsecond line\nthird line".to_owned(),
            }],
        },
    );
    let details = tool_file_card_details(&read, Some(&read_result))
        .expect("read_file is an allowlisted file tool");
    assert_eq!(details.title, "Read notes/todo.txt");
    assert_eq!(details.preview.as_deref(), Some("3 lines"));
    assert!(
        !details
            .preview
            .as_deref()
            .unwrap_or_default()
            .contains("PRIVATE_CONTENT_MARKER")
    );

    let write_id = ToolCallId::new();
    let write = ToolCall::new(
        write_id,
        "project.write_file",
        serde_json::json!({
            "path":"todo.txt",
            "content":"WRITE_SECRET_MARKER\nsecond line",
            "expected_hash":null
        }),
    )
    .expect("valid file tool call");
    let write_result = ToolResult::new(
        write_id,
        None,
        ToolOutcome::Success {
            content: vec![ContentBlock::Text {
                text: "File installed".to_owned(),
            }],
        },
    );
    let details = tool_file_card_details(&write, Some(&write_result))
        .expect("write_file is an allowlisted file tool");
    assert_eq!(details.title, "Wrote todo.txt");
    assert_eq!(details.preview.as_deref(), Some("2 lines"));
    assert!(
        !details
            .preview
            .as_deref()
            .unwrap_or_default()
            .contains("WRITE_SECRET_MARKER")
    );
}

#[test]
fn denied_file_tool_card_names_the_blocked_action_and_shows_the_plain_reason() {
    let call_id = ToolCallId::new();
    let call = ToolCall::new(
        call_id,
        "project.write_file",
        serde_json::json!({
            "path": "todo.txt",
            "content": "This write was denied.",
            "expected_hash": null
        }),
    )
    .expect("valid file tool call");
    let result = ToolResult::new(
        call_id,
        None,
        ToolOutcome::Denied {
            reason: "A project rule stopped this.".to_owned(),
        },
    );

    let details = tool_file_card_details(&call, Some(&result))
        .expect("write_file is an allowlisted file tool");
    assert_eq!(details.title, "Blocked: Write todo.txt");
    assert_eq!(
        details.preview.as_deref(),
        Some("A project rule stopped this.")
    );
}

#[test]
fn file_tool_card_preview_counts_complete_page_text_and_hides_partial_page_count() {
    let call_id = ToolCallId::new();
    let call = ToolCall::new(
        call_id,
        "project.read_file",
        serde_json::json!({"path":"large.txt"}),
    )
    .expect("valid file tool call");
    let result_for_page = |text: String| {
        ToolResult::new(
            call_id,
            None,
            ToolOutcome::Success {
                content: vec![ContentBlock::Text { text }],
            },
        )
    };
    let page = |page_text: &str, offset: usize, complete: bool, has_more: bool| {
        let end_offset = offset + page_text.len();
        let total_bytes = if has_more { 1_048_577 } else { end_offset };
        serde_json::json!({
            "text": page_text,
            "version": "observed-version",
            "offset": offset,
            "end_offset": end_offset,
            "total_bytes": total_bytes,
            "next_offset": if has_more { Some(end_offset) } else { None },
            "has_more": has_more,
            "complete": complete,
            "edit_receipt": false,
            "consistency": "observed_content_not_atomic_snapshot"
        })
        .to_string()
    };

    let complete = result_for_page(page("first\nsecond\nthird", 0, true, false));
    let complete_details = tool_file_card_details(&call, Some(&complete))
        .expect("read_file is an allowlisted file tool");
    assert_eq!(complete_details.preview.as_deref(), Some("3 lines"));

    let partial = result_for_page(page("first\nsecond", 0, false, true));
    let partial_details = tool_file_card_details(&call, Some(&partial))
        .expect("read_file is an allowlisted file tool");
    assert_eq!(partial_details.preview, None);

    let last_partial = result_for_page(page("second\nthird", 65_536, false, false));
    let last_partial_details = tool_file_card_details(&call, Some(&last_partial))
        .expect("read_file is an allowlisted file tool");
    assert_eq!(last_partial_details.preview, None);
}

#[test]
fn file_tool_card_preview_suppresses_empty_failed_invalid_and_hook_results() {
    let empty_id = ToolCallId::new();
    let empty_read = ToolCall::new(
        empty_id,
        "project.read_file",
        serde_json::json!({"path":"empty.txt"}),
    )
    .expect("valid file tool call");
    let empty_result = ToolResult::new(
        empty_id,
        None,
        ToolOutcome::Success {
            content: vec![ContentBlock::Text {
                text: "  \n".to_owned(),
            }],
        },
    );
    let details = tool_file_card_details(&empty_read, Some(&empty_result))
        .expect("read_file is an allowlisted file tool");
    assert_eq!(details.title, "Read empty.txt");
    assert_eq!(details.preview, None);

    let failed_id = ToolCallId::new();
    let failed_write = ToolCall::new(
        failed_id,
        "project.write_file",
        serde_json::json!({
            "path":"todo.txt",
            "content":"must not preview",
            "expected_hash":null
        }),
    )
    .expect("valid file tool call");
    let failed_result = ToolResult::new(
        failed_id,
        None,
        ToolOutcome::Error {
            code: "write_failed".to_owned(),
            message: "write failed".to_owned(),
        },
    );
    let details = tool_file_card_details(&failed_write, Some(&failed_result))
        .expect("write_file is an allowlisted file tool");
    assert_eq!(details.title, "Write todo.txt");
    assert_eq!(details.preview, None);

    let invalid_path = ToolCall::new(
        ToolCallId::new(),
        "project.read_file",
        serde_json::json!({"path":"../private.txt"}),
    )
    .expect("tool call construction accepts untrusted paths");
    assert!(tool_file_card_details(&invalid_path, None).is_none());

    let hook_call = ToolCall::new(
        ToolCallId::new(),
        "hull_hook.PreToolUse",
        serde_json::json!({}),
    )
    .expect("valid hook tool call");
    assert!(tool_file_card_details(&hook_call, None).is_none());
}

#[test]
fn file_tool_card_path_and_preview_stay_bounded() {
    let call_id = ToolCallId::new();
    let path = format!("{}.txt", "nested/".repeat(40));
    let call = ToolCall::new(
        call_id,
        "project.read_file",
        serde_json::json!({"path":path}),
    )
    .expect("valid long project-relative path");
    let result = ToolResult::new(
        call_id,
        None,
        ToolOutcome::Success {
            content: vec![ContentBlock::Text {
                text: "line\n".repeat(1_000),
            }],
        },
    );

    let details = tool_file_card_details(&call, Some(&result))
        .expect("read_file is an allowlisted file tool");
    assert!(details.title.ends_with('…'));
    assert!(details.title.chars().count() <= MAX_TOOL_CARD_PATH_CHARS + "Read ".len() + 1);
    let preview = details.preview.expect("non-empty file has a line preview");
    assert!(preview.chars().count() <= MAX_TOOL_CARD_PREVIEW_CHARS);
}

#[test]
fn transcript_rows_summarize_hook_events_and_hide_file_hashes() {
    let hash = "ab".repeat(32);
    let hook_call = Message::new(
        MessageId::new(),
        Role::Assistant,
        vec![ContentBlock::ToolCall(
            ToolCall::new(
                ToolCallId::new(),
                "hull_hook.PreToolUse",
                serde_json::json!({}),
            )
            .unwrap(),
        )],
    );
    assert_eq!(transcript_display_message(&hook_call), None);

    let hook = Message::new(
        MessageId::new(),
        Role::System,
        vec![ContentBlock::Text {
            text: "Hook diagnostic from project hooks.json: PreToolUse hook 'policy gate' failed (exit 1)".to_owned(),
        }],
    );
    assert_eq!(transcript_display_message(&hook), None);

    let hook_exit = Message::new(
        MessageId::new(),
        Role::Tool,
        vec![ContentBlock::Text {
            text: "Tool error: exit_status: Some(2)\nstdout:\n\nstderr:\nHOOK-BLOCKED-WRITE\n"
                .to_owned(),
        }],
    );
    assert_eq!(transcript_display_message(&hook_exit), None);
    assert!(transcript_message_for_display(&hook, &std::collections::HashSet::new()).is_none());
    assert!(
        transcript_message_for_display(&hook_exit, &std::collections::HashSet::new()).is_none()
    );

    let write = Message::new(
        MessageId::new(),
        Role::Tool,
        vec![ContentBlock::Text {
            text: format!("installed src/notes.md {hash}"),
        }],
    );
    assert_eq!(
        transcript_display_message(&write),
        Some(("Tool", "Wrote src/notes.md".to_owned()))
    );

    let undo = Message::new(
        MessageId::new(),
        Role::Tool,
        vec![ContentBlock::Text {
            text: format!("Restored src/notes.md after undo; SHA-256: {hash}"),
        }],
    );
    let (_, display) = transcript_display_message(&undo).expect("tool message is displayed");
    assert!(display.contains("src/notes.md"));
    assert!(display.contains("[hash hidden]"));
    assert!(!display.contains(&hash));
}

#[test]
fn transcript_shows_invalid_json_hook_diagnostics() {
    let message = Message::new(
        MessageId::new(),
        Role::System,
        vec![ContentBlock::Text {
            text: "Hook diagnostic from project hooks.json: hook process output was not valid JSON"
                .to_owned(),
        }],
    );
    assert!(transcript_message_for_display(&message, &std::collections::HashSet::new()).is_some());
    assert_eq!(
        transcript_display_message(&message),
        Some(("Hook", "Invalid JSON output".to_owned()))
    );

    let contextual = Message::new(
        MessageId::new(),
        Role::System,
        vec![ContentBlock::Text {
            text: "Hook diagnostic from project hooks.json: UserPromptSubmit hook 'policy prompt' failed (exit 1); hook process output was not valid JSON".to_owned(),
        }],
    );
    assert!(
        transcript_message_for_display(&contextual, &std::collections::HashSet::new()).is_some()
    );
    assert_eq!(
        transcript_display_message(&contextual),
        Some(("Hook", "Invalid JSON output".to_owned()))
    );
}
