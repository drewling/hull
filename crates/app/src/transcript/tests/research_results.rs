use super::*;

#[test]
fn recorded_inbox_question_has_a_readable_summary_and_keeps_the_full_payload() {
    let decision_id = "5f6f1114-5773-49c8-9b35-0a6e3a17d821";
    let payload = format!(r#"{{"decision_id":"{decision_id}","outcome":"recorded"}}"#);
    let message = Message::new(
        MessageId::new(),
        Role::Tool,
        vec![ContentBlock::ToolResult(ToolResult::new(
            ToolCallId::new(),
            None,
            ToolOutcome::Success {
                content: vec![ContentBlock::Text {
                    text: payload.clone(),
                }],
            },
        ))],
    );

    let result = inbox_question_result_for_message(&message)
        .expect("recorded Inbox question result should be recognized");
    assert_eq!(result.summary, "Inbox question recorded");
    assert!(!result.summary.contains(decision_id));
    assert!(result.details.contains(decision_id));
    assert!(message_text(&message).contains(&payload));

    let unrelated = Message::new(
        MessageId::new(),
        Role::Tool,
        vec![ContentBlock::ToolResult(ToolResult::new(
            ToolCallId::new(),
            None,
            ToolOutcome::Success {
                content: vec![ContentBlock::Text {
                    text: r#"{"decision_id":"decision-id","outcome":"answered"}"#.to_owned(),
                }],
            },
        ))],
    );
    assert!(inbox_question_result_for_message(&unrelated).is_none());
}

#[test]
fn inbox_question_details_keep_summary_and_bound_long_payload() {
    let decision_id = "5f6f1114-5773-49c8-9b35-0a6e3a17d821";
    let payload = format!(
        r#"{{"decision_id":"{decision_id}","outcome":"recorded","details":"https://private.example/status?token=secret {}"}}"#,
        "x".repeat(MAX_HOOK_TOOL_RESULT_CHARS * 2),
    );
    let result = ToolResult::new(
        ToolCallId::new(),
        None,
        ToolOutcome::Success {
            content: vec![ContentBlock::Text { text: payload }],
        },
    );

    let details = tool_result_details_text(Some(&result));

    assert!(details.starts_with("Inbox question recorded\n{"));
    assert!(details.contains(decision_id));
    assert!(details.contains("[URL redacted]"));
    assert!(!details.contains("private.example"));
    assert!(!details.contains("token=secret"));
    assert!(details.chars().count() <= MAX_HOOK_TOOL_RESULT_CHARS + 1);
    assert!(details.ends_with('…'));
}

#[test]
fn fetch_result_copy_omits_urls_and_keeps_inert_bounded_preview() {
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
}

#[test]
fn research_results_report_empty_unavailable_and_failed_fetch_states() {
    let empty = research_result_from_json(
        r#"{"query":"q","status":"empty","content_notice":"untrusted","results":[],"attempts":[]}"#,
    )
    .expect("empty search result should be recognized");
    assert!(empty.summary.contains("no results"));

    let unavailable = research_result_from_json(
        r#"{"query":"q","status":"unavailable","content_notice":"untrusted","results":[],"attempts":[]}"#,
    )
    .expect("unavailable search result should be recognized");
    assert!(unavailable.summary.contains("unavailable"));

    let failed_fetch = research_result_from_json(
        r#"{"status":"unsupported_content_type","original_url":"https://example.com/private","final_url":"https://example.com/private","retrieved_at":"2026-11-03T00:00:00Z","content_type":"text/html","markdown":"must not display","truncated":false,"redirects":[]}"#,
    )
    .expect("failed fetch result should be recognized");
    assert!(failed_fetch.summary.contains("unavailable"));
    assert!(!failed_fetch.copy_text().contains("must not display"));
    assert!(!failed_fetch.copy_text().contains("example.com"));
}

#[test]
fn unrelated_tool_json_is_not_projected_as_a_research_result() {
    assert!(research_result_from_json(r#"{"results":[],"status":"success"}"#).is_none());
    assert!(
        research_result_from_json(
            r#"{"status":"ok","final_url":"https://example.com","markdown":"page"}"#
        )
        .is_none()
    );
}

#[test]
fn tool_error_copy_redacts_embedded_web_urls() {
    let message = Message::new(
        MessageId::new(),
        Role::Tool,
        vec![ContentBlock::ToolResult(ToolResult::new(
            ToolCallId::new(),
            None,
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
}

#[test]
fn unavailable_tool_errors_hide_the_available_tool_inventory() {
    let message = Message::new(
        MessageId::new(),
        Role::Tool,
        vec![ContentBlock::ToolResult(ToolResult::new(
            ToolCallId::new(),
            None,
            ToolOutcome::Error {
                code: "tool_unavailable".to_owned(),
                message: "This tool name is unavailable for the current request. Available tools: project.list, project.read, shell.exec".to_owned(),
            },
        ))],
    );
    let displayed = message_text(&message);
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
