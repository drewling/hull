use super::*;

#[test]
fn fetch_results_keep_previews_bounded_and_hide_raw_content_and_urls() {
    let result = research_result_from_json(
        r#"{"status":"ok","original_url":"https://example.com/page?token=original-secret","final_url":"https://example.com/page?token=raw-secret#private-fragment","retrieved_at":"2026-11-03T00:00:00Z","content_type":"text/markdown","markdown":"Text with [link](https://linked.example/a(b)c?auth=page-secret)","truncated":true,"redirects":[]}"#,
    )
    .expect("structured fetch result should be recognized");

    let copied = result.copy_text();
    assert_eq!(result.summary, "Web fetch");
    assert!(!copied.contains("example.com"));
    assert!(copied.contains("[URL redacted]"));
    assert!(copied.contains("truncated"));
    assert!(!copied.contains("original-secret"));
    assert!(!copied.contains("raw-secret"));
    assert!(!copied.contains("private-fragment"));
    assert!(!copied.contains("page-secret"));
    assert!(!copied.contains("original_url"));

    let long_preview = "x".repeat(MAX_FETCH_PREVIEW_CHARS + 10);
    let payload = format!(
        r#"{{"status":"ok","original_url":"https://example.com","final_url":"https://example.com","retrieved_at":"2026-11-03T00:00:00Z","content_type":"text/markdown","markdown":"{long_preview}","truncated":false,"redirects":[]}}"#
    );
    let bounded =
        research_result_from_json(&payload).expect("long fetch result should be recognized");
    let copied = bounded.copy_text();
    let preview = copied.lines().last().unwrap_or_default();
    assert_eq!(preview.chars().count(), MAX_FETCH_PREVIEW_CHARS + 1);
    assert!(preview.ends_with('…'));

    let failed_fetch = research_result_from_json(
        r#"{"status":"unsupported_content_type","original_url":"https://example.com/private","final_url":"https://example.com/private","retrieved_at":"2026-11-03T00:00:00Z","content_type":"text/html","markdown":"must not display","truncated":false,"redirects":[]}"#,
    )
    .expect("failed fetch result should be recognized");
    assert!(failed_fetch.summary.contains("unavailable"));
    assert!(!failed_fetch.copy_text().contains("must not display"));
    assert!(!failed_fetch.copy_text().contains("example.com"));
}

#[test]
fn tool_errors_redact_urls_and_hide_available_tool_inventory() {
    let message = Message::new(
        MessageId::new(),
        Role::Tool,
        vec![ContentBlock::ToolResult(ToolResult::new(
            ToolCallId::new(),
            ToolOutcome::Error {
                code: "redirect_stopped".to_owned(),
                message: "Stopped destination: https://private.example/account/reset?token=secret"
                    .to_owned(),
            },
        ))],
    );

    let copied = message_text(&message);
    assert!(copied.contains("Tool error:"));
    assert!(copied.contains("[URL redacted]"));
    assert!(!copied.contains("private.example"));
    assert!(!copied.contains("/account/reset"));
    assert!(!copied.contains("secret"));

    let unavailable = Message::new(
        MessageId::new(),
        Role::Tool,
        vec![ContentBlock::ToolResult(ToolResult::new(ToolCallId::new(),
            ToolOutcome::Error {
                code: "tool_unavailable".to_owned(),
                message: "This tool name is unavailable for the current request. Available tools: project.list, project.read, shell.exec".to_owned(),
            },
        ))],
    );
    let displayed = message_text(&unavailable);
    assert!(displayed.contains("unavailable for the current request"));
    assert!(!displayed.contains("Available tools:"));
    assert!(!displayed.contains("project.list"));
}

#[test]
fn tool_aliases_show_the_original_host_and_action_name() {
    assert_eq!(
        tool_name_display("hull_70726f6a6563742e7765625f6665746368"),
        ("Web Fetch".to_owned(), Some("project".to_owned()))
    );
    assert_eq!(
        decode_provider_tool_name("shell_exec").as_deref(),
        Some("shell_exec")
    );
    assert_eq!(
        tool_name_display("hull_deadbeef"),
        ("Unknown tool".to_owned(), None)
    );
}

#[test]
fn shell_results_show_the_command_output_with_real_line_breaks() {
    let show = |tool: &str, envelope: serde_json::Value| {
        let call =
            hull_core::ToolCall::new(ToolCallId::new(), tool, serde_json::json!({})).unwrap();
        let result = ToolResult::new(
            call.id(),
            ToolOutcome::Success {
                content: vec![ContentBlock::Text {
                    text: envelope.to_string(),
                }],
            },
        );
        shell_result_text(&call, Some(&result))
    };
    let envelope = |code, output| serde_json::json!({"task_id": "t", "status": "completed", "exit_code": code, "output": output});
    assert_eq!(
        show("shell", envelope(0, "---\nname: demo\n")).as_deref(),
        Some("---\nname: demo\n")
    );
    assert_eq!(
        show("shell", envelope(2, "boom\n")).as_deref(),
        Some("Exit code 2\nboom\n")
    );
    let cut = serde_json::json!({"task_id": "t", "status": "timed_out", "exit_code": null, "detail": "Timed out after 30s", "output": "partial", "has_more": true});
    assert_eq!(
        show("shell", cut.clone()).as_deref(),
        Some("Status timed_out\nTimed out after 30s\npartial\nMore output not shown.")
    );
    assert_eq!(show("other_tool", cut), None);
    // Long cut output keeps the note after the row's own length limit.
    let long = serde_json::json!({"task_id": "t", "status": "completed", "exit_code": 0, "output": "1\n".repeat(20_000), "has_more": true});
    assert!(show("shell", long).is_some_and(|text| text.ends_with("…\nMore output not shown.")));
}
