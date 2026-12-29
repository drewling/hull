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
fn search_results_name_each_source_and_link_only_safe_public_pages() {
    // url, title, whether the line opens a page, and the lines shown for the result.
    let cases: [(&str, &str, Option<&str>, &[&str]); 16] = [
        (
            "https://docs.rs/url/latest#install",
            "url crate",
            Some("https://docs.rs/url/latest"),
            &["url crate", "docs.rs"],
        ),
        (
            "https://www.rust-lang.org/learn?lang=en",
            "",
            Some("https://www.rust-lang.org/learn?lang=en"),
            &["www.rust-lang.org"],
        ),
        (
            "https://example.com/a",
            "https://example.com/a?token=title-secret",
            Some("https://example.com/a"),
            &["example.com"],
        ),
        (
            "https://files.example.com/a?X-Amz-Signature=signed-secret",
            "Signed file",
            None,
            &["Signed file", "files.example.com"],
        ),
        (
            "https://example.com/cb?access_token=query-secret",
            "Callback",
            None,
            &["Callback", "example.com"],
        ),
        (
            "https://user:password-secret@example.com/",
            "Login",
            None,
            &["Login", "example.com"],
        ),
        (
            "https://example.com/%E2%80%AEtxt.exe",
            "Bidi",
            None,
            &["Bidi", "example.com"],
        ),
        (
            "http://example.com/plain",
            "Plain",
            None,
            &["Plain", "example.com"],
        ),
        ("https://127.0.0.1/admin", "Loopback", None, &["Loopback"]),
        (
            "https://news.example.com/item?id=7&utm_source=openai",
            "Tracked",
            Some("https://news.example.com/item?id=7&utm_source=openai"),
            &["Tracked", "news.example.com"],
        ),
        (
            "https://example.com/a?session_id=secret",
            "Session",
            None,
            &["Session", "example.com"],
        ),
        (
            "https://example.com/a?oauth_signature=secret",
            "OAuth",
            None,
            &["OAuth", "example.com"],
        ),
        (
            "https://example.com/a?auth_code=secret&password_reset=secret",
            "Reset",
            None,
            &["Reset", "example.com"],
        ),
        ("https://printer.corp/status", "Printer", None, &["Printer"]),
        (
            "https://example.com/b",
            "example.com/download?sig=title-secret#private",
            Some("https://example.com/b"),
            &["example.com"],
        ),
        ("file:///etc/passwd", "File", None, &["File"]),
    ];
    for (url, title, link, lines) in cases {
        let payload = serde_json::json!({
            "query": "q", "status": "success", "content_notice": "untrusted", "attempts": [],
            "results": [{"title": title, "url": url, "snippet": null, "provider": "openai"}],
        });
        let result = research_result_from_json(&payload.to_string()).expect("search result");
        let shown = result
            .details
            .iter()
            .map(|line| line.text.as_str())
            .collect::<Vec<_>>();
        let mut expected = lines.to_vec();
        expected.push("Searched with OpenAI");
        assert_eq!(shown, expected, "{url}");
        assert_eq!(result.details[0].link.as_deref(), link, "{url}");
        assert!(result.details[1..].iter().all(|line| line.link.is_none()));
        assert!(!result.copy_text().contains("secret"), "{url}");
        assert!(!result.copy_text().contains("://"), "{url}");
    }
}

#[test]
fn search_text_redacts_addresses_written_without_a_scheme() {
    let snippet = "Get (files.example.com/a?sig=one-secret), example.com#two-secret or \
                   user:three-secret@example.com. Node.js? Yes: docs.rs/url.";
    let payload = serde_json::json!({
        "query": "q", "status": "success", "content_notice": "untrusted", "attempts": [],
        "results": [{"title": "Read example.com/x?key=four-secret now", "snippet": snippet}],
    });
    let copied = research_result_from_json(&payload.to_string())
        .expect("search result")
        .copy_text();
    assert!(!copied.contains("secret"), "{copied}");
    assert!(copied.contains("Node.js? Yes: docs.rs/url."), "{copied}");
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
