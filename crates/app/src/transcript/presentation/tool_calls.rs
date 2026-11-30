mod row;

use super::{
    Button, CompactionDivider, ContentBlock, MAX_HOOK_TOOL_RESULT_CHARS, MAX_TOOL_CARD_PATH_CHARS,
    MAX_TOOL_CARD_PREVIEW_CHARS, Message, ToolFileCardDetails, ToolResult, TranscriptMessageKey,
    TranscriptRenderContext, append_content, bounded_text, div,
    inbox_question_result_for_tool_result, px, redact_embedded_urls, render_plain_message_row,
    research_result_from_content, visible_tool_error,
};
use crate::theme::ActiveHullTheme as _;
use gpui::prelude::*;
use gpui_component::ActiveTheme as _;

/// FigCraft bounds for a collapsed-success transcript tool row.
const COLLAPSED_TOOL_ROW_MAX_WIDTH: f32 = 672.0;
const NARROW_TOOL_ROW_MAX_WIDTH: f32 = 464.0;
const TOOL_ROW_NARROW_BREAKPOINT: f32 = 960.0;

pub(super) fn render_tool_call_row(
    message: &Message,
    key: TranscriptMessageKey,
    display_sequence: u64,
    render_context: &TranscriptRenderContext<'_>,
) -> gpui::Div {
    let plain_content = message
        .content()
        .iter()
        .filter(|block| !matches!(block, ContentBlock::ToolCall(_)))
        .cloned()
        .collect::<Vec<_>>();
    let mut row = div().w_full().flex().flex_col();
    if !plain_content.is_empty() {
        let plain = Message::new(message.id(), message.role(), plain_content);
        row = row.child(render_plain_message_row(
            &plain,
            key,
            display_sequence,
            None,
            CompactionDivider::First,
            render_context,
        ));
    }
    for call in message.content().iter().filter_map(|block| match block {
        ContentBlock::ToolCall(call) => Some(call),
        ContentBlock::Text { .. }
        | ContentBlock::Image { .. }
        | ContentBlock::File { .. }
        | ContentBlock::ToolResult(_) => None,
    }) {
        row = row.child(render_tool_call_card(call, key, render_context));
    }
    row
}

fn render_tool_call_card(
    call: &hull_core::ToolCall,
    message_key: TranscriptMessageKey,
    render_context: &TranscriptRenderContext<'_>,
) -> gpui::Div {
    let cx = render_context.cx;
    let call_key = (message_key, call.id());
    let expanded = render_context.expanded_tool_calls.contains(&call_key);
    let result = render_context
        .tool_pairs
        .results
        .get(&(message_key.run(), call.id()));
    let (tool_name, host_name) = tool_name_display(call.name());
    let file_details = tool_file_card_details(call, result);
    let status = tool_call_status(result, cx).0;
    let id = format!(
        "transcript-tool-call-{}-{}",
        message_key.suffix(),
        call.id()
    );
    let weak = render_context.weak.clone();
    let failed_or_denied = is_failure_or_denied(result);
    let display_tool_name = if failed_or_denied && file_details.is_none() {
        sentence_case_tool_name(&tool_name)
    } else {
        tool_name
    };
    let name = if let Some(details) = &file_details {
        details.title.clone()
    } else if let Some(summary) = row::skill_call_title(call, result) {
        summary
    } else if let Some(host) = host_name {
        format!("{host} · {display_tool_name}")
    } else {
        display_tool_name
    };
    let denied = is_denied_result(result);
    let collapsed_success = !expanded
        && matches!(
            result.map(ToolResult::outcome),
            Some(hull_core::ToolOutcome::Success { .. })
        );
    let message_success = call.name() == "send_message"
        && matches!(
            result.map(ToolResult::outcome),
            Some(hull_core::ToolOutcome::Success { .. })
        );
    let preview = file_details
        .as_ref()
        .and_then(|details| details.preview.as_deref());
    let count = collapsed_success_preview(call.name(), preview);
    let expanded_count = expanded
        && count.is_some()
        && matches!(
            result.map(ToolResult::outcome),
            Some(hull_core::ToolOutcome::Success { .. })
        );
    let row = if collapsed_success || message_success || expanded_count {
        row::render_collapsed_success_tool_row(&name, count, expanded, cx)
    } else {
        row::render_tool_call_row(&name, file_details.as_ref(), result, expanded, cx)
    };
    let action = if expanded { "Hide" } else { "Show" };
    let accessible_title = visible_tool_call_title(&name, result);
    let accessibility_label = if failed_or_denied {
        format!("{action} details for {accessible_title}")
    } else {
        format!("{action} details for {accessible_title}, status {status}")
    };
    let button = Button::new(id.clone());
    let button =
        crate::components::apply_action_variant(button, crate::components::ActionVariant::Ghost)
            .debug_selector(move || id.clone())
            .accessibility_label(accessibility_label)
            .tooltip(if expanded {
                "Hide tool details"
            } else {
                "Show tool details"
            })
            .child(row)
            .on_click(move |_, _, cx| {
                // The view or window may already be closed.
                let _released_view = weak.update(cx, |this, cx| {
                    if !this.rows.iter().any(|row| {
                        row.key() == message_key
                            && row.message().content().iter().any(|block| {
                                matches!(block, ContentBlock::ToolCall(call) if call.id() == call_key.1)
                            })
                    }) {
                        return;
                    }
                    if !this.expanded_tool_calls.remove(&call_key) {
                        this.expanded_tool_calls.insert(call_key);
                    }
                    this.list.pause_following_tail();
                    this.list.remeasure();
                    cx.notify();
                });
            });
    let button = if collapsed_success || message_success {
        button
            .w_full()
            .min_w_0()
            .max_w(px(COLLAPSED_TOOL_ROW_MAX_WIDTH))
            .h(px(crate::theme::LIST_ROW_HEIGHT))
            .px(px(crate::theme::spacing::XS))
    } else {
        button
            .w_full()
            .min_w_0()
            .when(failed_or_denied, |this| {
                this.h(px(crate::theme::LIST_ROW_HEIGHT))
            })
            .when(!expanded && failed_or_denied, |this| {
                this.pr(px(crate::theme::spacing::XS))
            })
    };
    let mut card = div().w_full().py(px(crate::theme::spacing::XS));
    card = if collapsed_success || message_success {
        card.px(px(crate::theme::spacing::XS))
            .flex()
            .flex_col()
            .items_center()
    } else {
        card.px(px(crate::theme::spacing::MD))
            .max_w(px(
                COLLAPSED_TOOL_ROW_MAX_WIDTH + 2.0 * crate::theme::spacing::MD
            ))
            .mx_auto()
    };
    if failed_or_denied {
        let row_width =
            if render_context.window.bounds().size.width < px(TOOL_ROW_NARROW_BREAKPOINT) {
                NARROW_TOOL_ROW_MAX_WIDTH
            } else {
                COLLAPSED_TOOL_ROW_MAX_WIDTH
            };
        card = card.max_w(px(row_width + 2.0 * crate::theme::spacing::MD));
    }
    card = card.child(button);
    if expanded {
        let mut details = tool_result_details_text(result);
        if message_success
            && let Some(text) = call
                .arguments()
                .get("text")
                .and_then(serde_json::Value::as_str)
        {
            let text = clean_tool_output(text);
            if !text.is_empty() {
                details = text;
            }
        }
        if !details.is_empty() {
            let result_block = render_tool_result_block(&details, result, message_success, cx);
            let result_card = if denied {
                div()
                    .w_full()
                    .mt(px(crate::theme::spacing::XS))
                    .pb(px(crate::theme::spacing::XS))
                    .child(result_block)
            } else {
                div()
                    .w_full()
                    .when(message_success, |this| {
                        this.max_w(px(COLLAPSED_TOOL_ROW_MAX_WIDTH))
                    })
                    .pb(px(crate::theme::spacing::XS))
                    .child(result_block)
            };
            card = card.child(result_card);
        }
    }
    card
}

fn tool_call_status(result: Option<&ToolResult>, cx: &gpui::App) -> (&'static str, gpui::Rgba) {
    let theme = cx.hull_theme();
    match result.map(ToolResult::outcome) {
        Some(hull_core::ToolOutcome::Success { .. }) => ("Done", theme.text_muted),
        Some(hull_core::ToolOutcome::Error { code, .. }) if code == "tool_unavailable" => {
            ("Unavailable", theme.status_error)
        }
        Some(hull_core::ToolOutcome::Error { .. }) => ("Failed", theme.status_error),
        Some(hull_core::ToolOutcome::Denied { .. }) => ("Denied", theme.status_error),
        Some(hull_core::ToolOutcome::Cancelled) => ("Cancelled", theme.text_muted),
        None => ("Running", theme.status_waiting),
    }
}

fn visible_tool_call_title(name: &str, result: Option<&ToolResult>) -> String {
    match result.map(ToolResult::outcome) {
        Some(hull_core::ToolOutcome::Error { code, .. }) if code != "tool_unavailable" => {
            format!("{name} · Failed")
        }
        Some(hull_core::ToolOutcome::Denied { .. }) => format!("{name} · Denied"),
        _ => name.to_owned(),
    }
}

fn is_failure_or_denied(result: Option<&ToolResult>) -> bool {
    matches!(
        result.map(ToolResult::outcome),
        Some(hull_core::ToolOutcome::Error { code, .. }) if code != "tool_unavailable"
    ) || is_denied_result(result)
}

fn is_denied_result(result: Option<&ToolResult>) -> bool {
    matches!(
        result.map(ToolResult::outcome),
        Some(hull_core::ToolOutcome::Denied { .. })
    )
}

fn sentence_case_tool_name(name: &str) -> String {
    let mut words = name.split_whitespace();
    let Some(first) = words.next() else {
        return String::new();
    };
    std::iter::once(first.to_owned())
        .chain(words.map(str::to_lowercase))
        .collect::<Vec<_>>()
        .join(" ")
}

fn render_tool_result_block(
    text: &str,
    result: Option<&ToolResult>,
    message: bool,
    cx: &gpui::App,
) -> gpui::Div {
    let failed_or_denied = is_failure_or_denied(result);
    let theme = cx.hull_theme();
    let mut content = div()
        .w_full()
        .rounded(px(crate::theme::CONTROL_RADIUS))
        .bg(theme.surface)
        .px(px(crate::theme::spacing::MD))
        .py(px(crate::theme::spacing::SM))
        .text_size(px(if message {
            crate::theme::BODY_SIZE
        } else {
            crate::theme::META_SIZE
        }))
        .line_height(px(crate::theme::BODY_LINE_HEIGHT))
        .font_weight(gpui::FontWeight::NORMAL)
        .text_color(theme.text);
    if failed_or_denied || message {
        content = content.font_family(".AppleSystemUIFont");
    } else {
        content = content.font_family(cx.theme().mono_font_family.clone());
    }
    #[cfg(test)]
    let content = {
        use gpui_kit::TestSupportExt as _;
        content
            .id("transcript-tool-result")
            .aria_label(text.to_owned())
            .test_support()
    };
    div().w_full().child(content.child(text.to_owned()))
}

pub(in crate::transcript) fn tool_result_details_text(result: Option<&ToolResult>) -> String {
    let Some(result) = result else {
        return String::new();
    };
    let details = if let Some(inbox_question) = inbox_question_result_for_tool_result(result) {
        format!("{}\n{}", inbox_question.summary, inbox_question.details)
    } else {
        match result.outcome() {
            hull_core::ToolOutcome::Success { content } => {
                if let Some(research_result) = research_result_from_content(content) {
                    research_result.copy_text()
                } else {
                    let mut parts = Vec::new();
                    append_content(&mut parts, content);
                    if parts.is_empty() {
                        "Completed without output".to_owned()
                    } else {
                        parts.join("\n")
                    }
                }
            }
            hull_core::ToolOutcome::Error { code, message } => {
                if let Some(summary) = super::pre_tool_use_error_summary(code, message) {
                    format!("Error: {summary}")
                } else {
                    format!("Error: {}", visible_tool_error(code, message))
                }
            }
            hull_core::ToolOutcome::Denied { reason } => format!("Tool denied: {reason}"),
            hull_core::ToolOutcome::Cancelled => "Tool call was cancelled.".to_owned(),
        }
    };
    clean_tool_output(&details)
}

fn clean_tool_output(text: &str) -> String {
    let clean = text
        .split('\n')
        .map(super::without_control_and_bidi)
        .collect::<Vec<_>>()
        .join("\n");
    let redacted = redact_embedded_urls(&clean);
    let redacted = super::credential_redaction::redact_tool_text(&redacted);
    bounded_text(&redacted, MAX_HOOK_TOOL_RESULT_CHARS)
}

pub(in crate::transcript) fn decode_provider_tool_name(name: &str) -> Option<String> {
    let Some(encoded) = name.strip_prefix("hull_") else {
        return Some(name.to_owned());
    };
    if encoded.len() % 2 != 0 || !encoded.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    let mut bytes = Vec::with_capacity(encoded.len() / 2);
    for pair in encoded.as_bytes().as_chunks::<2>().0 {
        let pair = std::str::from_utf8(pair).ok()?;
        bytes.push(u8::from_str_radix(pair, 16).ok()?);
    }
    String::from_utf8(bytes)
        .ok()
        .filter(|decoded| !decoded.is_empty() && !decoded.chars().any(char::is_control))
}

fn send_message_summary(
    arguments: &serde_json::Value,
    success: Option<&serde_json::Value>,
    failure: Option<&str>,
) -> Option<(String, Option<String>)> {
    let message = success.and_then(serde_json::Value::as_str);
    let queued_recipient = message
        .and_then(|message| message.strip_prefix("Message accepted for delivery to "))
        .and_then(|message| message.rsplit_once(" (seat "))
        .map(|(name, _)| name);
    let sent_recipient = message.and_then(|message| message.strip_prefix("Message sent to "));
    let recipient = arguments
        .get("to")
        .and_then(serde_json::Value::as_str)
        .or(queued_recipient)
        .or_else(|| sent_recipient.map(|name| name.trim_end_matches('.')))
        .or_else(|| {
            if arguments
                .get("seat_id")
                .is_some_and(serde_json::Value::is_string)
            {
                Some("the selected seat")
            } else if arguments
                .get("project_id")
                .is_some_and(serde_json::Value::is_string)
            {
                Some("the project lead")
            } else {
                None
            }
        })
        .map(|value| clean_tool_text(value, 48))?;
    let state = match (failure, queued_recipient, sent_recipient) {
        (Some(reason), _, _) => Some(format!("Couldn't send: {reason}")),
        (_, Some(_), _) => Some("Queued".to_owned()),
        (_, _, Some(_)) => Some("Sent".to_owned()),
        _ => None,
    };
    let excerpt = arguments
        .get("text")
        .and_then(serde_json::Value::as_str)
        .map(|value| clean_tool_text(value, 60))
        .map(|excerpt| format!("\"{excerpt}\""));
    let title = match state.as_deref() {
        Some("Queued") => format!("Queued (as last recorded) · {recipient}"),
        Some("Sent") => format!("Sent (as last recorded) · {recipient}"),
        _ => format!("Message to {recipient}"),
    };
    let preview = [state, excerpt]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" · ");
    Some((title, (!preview.is_empty()).then_some(preview)))
}

/// Text from a tool call a person can read: control and bidi characters dropped, URLs redacted,
/// bounded.
fn clean_tool_text(value: &str, limit: usize) -> String {
    let clean = super::without_control_and_bidi(value);
    let clean = redact_embedded_urls(clean.trim());
    bounded_text(
        &super::credential_redaction::redact_tool_text(&clean),
        limit,
    )
}

/// The text of a successful result (parsed as JSON when it is JSON) or a bounded error line.
fn tool_result_view(result: Option<&ToolResult>) -> (Option<serde_json::Value>, Option<String>) {
    let success: Option<serde_json::Value> = result
        .and_then(|result| match result.outcome() {
            hull_core::ToolOutcome::Success { content } => {
                content.iter().find_map(|block| match block {
                    ContentBlock::Text { text } => Some(text.clone()),
                    _ => None,
                })
            }
            _ => None,
        })
        .map(|text| serde_json::from_str(&text).unwrap_or(serde_json::Value::String(text)));
    let failure = result.and_then(|result| match result.outcome() {
        hull_core::ToolOutcome::Error { code, message } => Some(bounded_text(
            &super::credential_redaction::redact_tool_text(&visible_tool_error(code, message)),
            MAX_TOOL_CARD_PREVIEW_CHARS,
        )),
        _ => None,
    });
    (success, failure)
}

fn count_line(items: Option<&Vec<serde_json::Value>>, noun: &str, partial: bool) -> Option<String> {
    items.map(|items| {
        let plural = if items.len() == 1 { "" } else { "s" };
        let so_far = if partial { " so far" } else { "" };
        format!("{} {noun}{plural}{so_far}", items.len())
    })
}

fn run_state_line(state: &str) -> String {
    match state {
        "running" => "Still running".to_owned(),
        "completed" => "Finished".to_owned(),
        other => {
            let mut letters = other.chars();
            letters.next().map_or_else(String::new, |first| {
                first.to_uppercase().chain(letters).collect()
            })
        }
    }
}

/// One plain line for the host and project tools that move work between seats. Success only means
/// the call was accepted, so rows say "Sent" or "Queued", never "Delivered" or "Finished" unless
/// the result itself says the run finished.
fn team_tool_summary(
    call: &hull_core::ToolCall,
    result: Option<&ToolResult>,
    decoded_name: &str,
) -> Option<ToolFileCardDetails> {
    let arguments = call.arguments();
    let (success, failure) = tool_result_view(result);
    let field = |key: &str| success.as_ref().and_then(|value| value.get(key));
    let flag = |key: &str| field(key).and_then(serde_json::Value::as_bool) == Some(true);
    let (title, preview) = match decoded_name {
        "send_message" => send_message_summary(arguments, success.as_ref(), failure.as_deref())?,
        "list_projects" => {
            let projects = success.as_ref().and_then(serde_json::Value::as_array);
            (
                "Listed projects".to_owned(),
                count_line(projects, "project", false),
            )
        }
        "project.list_seats" => {
            let seats = field("seats").and_then(serde_json::Value::as_array);
            (
                "Listed seats".to_owned(),
                count_line(seats, "seat", flag("truncated")),
            )
        }
        "project.list_active_work" => {
            let items = field("items").and_then(serde_json::Value::as_array);
            (
                "Listed active work".to_owned(),
                count_line(items, "item", flag("has_more")),
            )
        }
        "project.read_task_result" => (
            "Checked task result".to_owned(),
            field("run_state")
                .and_then(serde_json::Value::as_str)
                .map(run_state_line),
        ),
        "project.ask_user" => ("Asked you a question".to_owned(), None),
        "project.set_working_directory" => ("Set working folder".to_owned(), None),
        "project.complete_work" => ("Marked work complete".to_owned(), None),
        _ => return None,
    };
    Some(ToolFileCardDetails {
        title,
        preview: preview
            .or(failure)
            .map(|text| super::credential_redaction::redact_tool_text(&text)),
    })
}

pub(in crate::transcript) fn tool_file_card_details(
    call: &hull_core::ToolCall,
    result: Option<&ToolResult>,
) -> Option<ToolFileCardDetails> {
    let decoded_name = decode_provider_tool_name(call.name())?;
    if let Some(summary) = team_tool_summary(call, result, &decoded_name) {
        return Some(summary);
    }
    let (action, is_write) = match decoded_name.as_str() {
        "project.read_file" => ("Read", false),
        "project.write_file" => ("Write", true),
        _ => return None,
    };
    let raw_path = call.arguments().get("path")?.as_str()?;
    if raw_path.chars().any(char::is_control) {
        return None;
    }
    let path = hull_core::ProjectRelativePath::new(raw_path.to_owned()).ok()?;
    let path = redact_embedded_urls(path.as_str())
        .split('/')
        .map(super::credential_redaction::redact_tool_text)
        .collect::<Vec<_>>()
        .join("/");
    let path = bounded_text(&path, MAX_TOOL_CARD_PATH_CHARS);
    if path.is_empty() {
        return None;
    }

    let is_denied = result
        .is_some_and(|result| matches!(result.outcome(), hull_core::ToolOutcome::Denied { .. }));
    let is_success = result
        .is_some_and(|result| matches!(result.outcome(), hull_core::ToolOutcome::Success { .. }));
    let title = if !is_write && result.is_none() {
        format!("Reading {path}")
    } else if is_denied {
        format!("Blocked: {action} {path}")
    } else if is_write && is_success {
        format!("Wrote {path}")
    } else {
        format!("{action} {path}")
    };
    let preview = if is_denied {
        result.and_then(|result| match result.outcome() {
            hull_core::ToolOutcome::Denied { reason } if !reason.trim().is_empty() => {
                let redacted = redact_embedded_urls(reason);
                let redacted = super::credential_redaction::redact_tool_text(&redacted);
                Some(bounded_text(&redacted, MAX_TOOL_CARD_PREVIEW_CHARS))
            }
            _ => None,
        })
    } else {
        None
    };
    Some(ToolFileCardDetails { title, preview })
}

fn collapsed_success_preview<'a>(tool_name: &str, preview: Option<&'a str>) -> Option<&'a str> {
    if matches!(
        decode_provider_tool_name(tool_name).as_deref(),
        Some("list_projects" | "project.list_seats" | "project.list_active_work")
    ) {
        preview
    } else {
        None
    }
}

pub(in crate::transcript) fn tool_name_display(name: &str) -> (String, Option<String>) {
    let Some(decoded) = decode_provider_tool_name(name) else {
        return ("Unknown tool".to_owned(), None);
    };
    let (host, name) = decoded
        .split_once('.')
        .map_or((None, decoded.as_str()), |(host, name)| {
            (Some(host.to_owned()), name)
        });
    let display = name
        .split(['_', '-'])
        .filter(|word| !word.is_empty())
        .map(|word| {
            let mut chars = word.chars();
            chars.next().map_or_else(String::new, |first| {
                first.to_uppercase().collect::<String>() + chars.as_str()
            })
        })
        .collect::<Vec<_>>()
        .join(" ");
    if display.is_empty() {
        ("Unknown tool".to_owned(), None)
    } else {
        (display, host)
    }
}

#[cfg(test)]
mod collapsed_success_display_tests {
    use super::{clean_tool_output, collapsed_success_preview};

    #[test]
    fn expanded_message_masks_credentials_and_preserves_lines() {
        let text = clean_tool_output(
            "First line\nsk-proj-fixture-token\n-----BEGIN PRIVATE KEY-----\nfixture-key-material\n-----END PRIVATE KEY-----\nLast line",
        );
        assert!(text.contains("First line\n"));
        assert!(text.contains("Last line"));
        assert!(!text.contains("sk-proj-fixture-token"));
        assert!(!text.contains("fixture-key-material"));
    }

    #[test]
    fn collapsed_success_titles_include_only_authoritative_list_counts() {
        assert_eq!(
            collapsed_success_preview("list_projects", Some("4 projects")),
            Some("4 projects")
        );
        assert_eq!(
            collapsed_success_preview("project.list_seats", Some("2 seats so far")),
            Some("2 seats so far")
        );
        assert_eq!(
            collapsed_success_preview("project.list_active_work", Some("0 items")),
            Some("0 items")
        );
        assert_eq!(
            collapsed_success_preview("send_message", Some("Sent · private excerpt")),
            None
        );
        assert_eq!(
            collapsed_success_preview("project.read_task_result", Some("Finished")),
            None
        );
    }
}

#[cfg(test)]
mod denial_status_tests {
    use super::*;

    #[gpui::test]
    fn denied_tool_rows_put_the_status_in_the_red_sentence_case_title(
        cx: &mut gpui::TestAppContext,
    ) {
        cx.update(|cx| {
            cx.set_global(crate::theme::Theme::for_appearance(
                gpui::WindowAppearance::Light,
                false,
            ));
            let theme = cx.hull_theme();
            let result = ToolResult::new(
                hull_core::ToolCallId::new(),
                hull_core::ToolOutcome::Denied {
                    reason: "A project rule stopped this.".to_owned(),
                },
            );
            let (status, color) = tool_call_status(Some(&result), cx);
            assert_eq!(status, "Denied");
            assert_eq!(color, theme.status_error);
            assert!(is_failure_or_denied(Some(&result)));
            assert!(is_denied_result(Some(&result)));
            assert_eq!(
                visible_tool_call_title(&sentence_case_tool_name("Run Checks"), Some(&result)),
                "Run checks · Denied"
            );
            assert!(matches!(
                row::tool_call_status_icon(&result),
                gpui_kit::assets::IconName::X
            ));
        });
    }

    #[test]
    fn success_running_unavailable_and_cancelled_titles_keep_their_existing_wording() {
        let completed = ToolResult::new(
            hull_core::ToolCallId::new(),
            hull_core::ToolOutcome::Success {
                content: Vec::new(),
            },
        );
        let unavailable = ToolResult::new(
            hull_core::ToolCallId::new(),
            hull_core::ToolOutcome::Error {
                code: "tool_unavailable".to_owned(),
                message: "unavailable".to_owned(),
            },
        );
        let cancelled = ToolResult::new(
            hull_core::ToolCallId::new(),
            hull_core::ToolOutcome::Cancelled,
        );

        assert_eq!(
            visible_tool_call_title("Read File", Some(&completed)),
            "Read File"
        );
        assert_eq!(visible_tool_call_title("Read File", None), "Read File");
        assert_eq!(
            visible_tool_call_title("Read File", Some(&unavailable)),
            "Read File"
        );
        assert_eq!(
            visible_tool_call_title("Read File", Some(&cancelled)),
            "Read File"
        );
        assert!(!is_failure_or_denied(Some(&unavailable)));
        assert!(!is_failure_or_denied(Some(&cancelled)));
        assert!(matches!(
            row::tool_call_status_icon(&completed),
            gpui_kit::assets::IconName::Check
        ));
        assert!(matches!(
            row::tool_call_status_icon(&unavailable),
            gpui_kit::assets::IconName::TriangleAlert
        ));
        assert!(matches!(
            row::tool_call_status_icon(&cancelled),
            gpui_kit::assets::IconName::CircleX
        ));
    }

    #[test]
    fn failed_tool_rows_put_the_failure_in_the_red_title_and_use_an_x_icon() {
        let result = ToolResult::new(
            hull_core::ToolCallId::new(),
            hull_core::ToolOutcome::Error {
                code: "fixture_error".to_owned(),
                message: "safe error".to_owned(),
            },
        );

        assert_eq!(
            visible_tool_call_title(&sentence_case_tool_name("Run Checks"), Some(&result)),
            "Run checks · Failed"
        );
        assert!(is_failure_or_denied(Some(&result)));
        assert!(matches!(
            row::tool_call_status_icon(&result),
            gpui_kit::assets::IconName::X
        ));
    }
}
