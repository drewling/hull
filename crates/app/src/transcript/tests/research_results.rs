use super::*;

#[test]
fn inbox_question_details_hide_raw_payload_while_copy_keeps_it() {
    let decision_id = "5f6f1114-5773-49c8-9b35-0a6e3a17d821";
    let payload = format!(
        r#"{{"decision_id":"{decision_id}","outcome":"recorded","details":"https://private.example/status?token=secret {}"}}"#,
        "x".repeat(MAX_HOOK_TOOL_RESULT_CHARS * 2),
    );
    let message = Message::new(
        MessageId::new(),
        Role::Tool,
        vec![ContentBlock::ToolResult(ToolResult::new(
            ToolCallId::new(),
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
    assert_eq!(result.details, "Ready for review in Inbox.");
    assert!(!result.details.contains(decision_id));
    assert!(!result.details.contains("decision_id"));
    let copy = message_text(&message);
    let copied_json: serde_json::Value = serde_json::from_str(&copy).expect("valid copied JSON");
    assert_eq!(copied_json["decision_id"], decision_id);
    assert_eq!(copied_json["outcome"], "recorded");
    let copied_details = copied_json["details"].as_str().expect("copied details");
    assert!(copied_details.contains("x".repeat(MAX_HOOK_TOOL_RESULT_CHARS * 2).as_str()));
    assert!(!copy.contains("token=secret"));
    let ContentBlock::ToolResult(tool_result) = &message.content()[0] else {
        panic!("recorded Inbox message contains one tool result");
    };
    let details = tool_result_details_text(Some(tool_result));

    assert_eq!(
        details,
        "Inbox question recorded\nReady for review in Inbox."
    );
    assert!(!details.contains(decision_id));
    assert!(!details.contains("decision_id"));
    assert!(!details.contains("private.example"));
    assert!(!details.contains("token=secret"));

    let unrelated = Message::new(
        MessageId::new(),
        Role::Tool,
        vec![ContentBlock::ToolResult(ToolResult::new(
            ToolCallId::new(),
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
fn fetch_results_keep_previews_bounded_and_hide_raw_content_and_urls() {
    let result = research_result_from_json(
        r#"{"status":"ok","original_url":"https://example.com/page?token=original-secret","final_url":"https://example.com/page?token=raw-secret#private-fragment","retrieved_at":"2026-11-03T00:00:00Z","content_type":"text/markdown","markdown":"Text with [link](https://linked.example/a(b)c?auth=page-secret)","truncated":true}"#,
    )
    .expect("structured fetch result should be recognized");

    let copied = result.copy_text();
    assert_eq!(result.summary, "Web fetch");
    assert!(!copied.contains("example.com"));
    assert!(copied.contains("[URL redacted]"));
    assert!(copied.contains("truncated"));
    assert!(copied.find("truncated") < copied.find("Text with"));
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

    let lines = (1..=20)
        .map(|line| format!("Line {line}"))
        .collect::<Vec<_>>()
        .join("\n");
    let many_lines = serde_json::json!({
        "status": "ok", "original_url": "https://example.com", "final_url": "https://example.com",
        "retrieved_at": "2026-11-03T00:00:00Z", "content_type": "text/plain",
        "markdown": lines, "truncated": false,
    });
    let copied = research_result_from_json(&many_lines.to_string())
        .unwrap()
        .copy_text();
    assert!(copied.contains("shortened preview"));
    assert!(copied.ends_with("Line 12"));
    assert!(!copied.contains("Line 13"));

    let failed_fetch = research_result_from_json(
        r#"{"status":"unsupported_content_type","original_url":"https://example.com/private","final_url":"https://example.com/private","retrieved_at":"2026-11-03T00:00:00Z","content_type":"text/html","markdown":"must not display","truncated":false,"redirects":[]}"#,
    )
    .expect("failed fetch result should be recognized");
    assert!(failed_fetch.summary.contains("unavailable"));
    assert!(!failed_fetch.copy_text().contains("must not display"));
    assert!(!failed_fetch.copy_text().contains("example.com"));
}

#[test]
fn search_copy_explains_provider_states_and_rejects_unrelated_json() {
    let empty = research_result_from_json(
        r#"{"query":"q","status":"empty","content_notice":"untrusted","results":[],"attempts":[]}"#,
    )
    .expect("empty search result should be recognized");
    assert!(empty.summary.contains("no results"));

    let partial = research_result_from_json(
        r#"{"query":"q","status":"partial","content_notice":"untrusted","results":[{"title":"One","provider":"tavily","snippet":"bounded"}],"attempts":[{"provider":"openai","reason":"empty_results"},{"provider":"exa","reason":"rate_limited"}]}"#,
    )
    .expect("partial search result should be recognized");
    let partial_copy = partial.copy_text();
    assert!(partial_copy.contains("Partial results. Some sources were unavailable."));
    assert!(partial_copy.contains("OpenAI returned no results."));
    assert!(partial_copy.contains("Exa temporarily rate limited the search."));
    assert!(partial_copy.contains("Source: tavily"));
    assert!(
        partial_copy
            .find("Exa temporarily rate limited")
            .unwrap_or(usize::MAX)
            < partial_copy.find("Source: tavily").unwrap_or(0)
    );

    let mut attempts = vec![
        serde_json::json!({"provider": "exa", "reason": "credential_rejected"}),
        serde_json::json!({"provider": "tavily", "reason": "provider_unavailable"}),
        serde_json::json!({"provider": "custom-search", "reason": "provider_unavailable"}),
        serde_json::json!({"provider": "private-search", "reason": "raw failure secret"}),
    ];
    attempts.extend(
        (attempts.len()..8)
            .map(|_| serde_json::json!({"provider": "exa", "reason": "rate_limited"})),
    );
    attempts.push(serde_json::json!({
        "provider": "configuration",
        "reason": "configuration_invalid"
    }));
    let unavailable_payload = serde_json::json!({
        "query": "q",
        "status": "unavailable",
        "content_notice": "untrusted",
        "results": [],
        "attempts": attempts,
    })
    .to_string();
    let unavailable = research_result_from_json(&unavailable_payload)
        .expect("unavailable search result should be recognized");
    let unavailable_copy = unavailable.copy_text();
    assert!(unavailable_copy.contains("Exa rejected its configured credential."));
    assert!(unavailable_copy.contains("Tavily is unavailable."));
    assert!(unavailable_copy.contains("Search provider is unavailable."));
    assert!(!unavailable_copy.contains("custom-search"));
    assert!(!unavailable_copy.contains("private-search"));
    assert!(!unavailable_copy.contains("raw failure secret"));
    assert!(!unavailable_copy.contains("Search configuration is invalid."));
    assert!(research_result_from_json(r#"{"results":[],"status":"success"}"#).is_none());
    assert!(
        research_result_from_json(
            r#"{"status":"ok","final_url":"https://example.com","markdown":"page"}"#
        )
        .is_none()
    );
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
