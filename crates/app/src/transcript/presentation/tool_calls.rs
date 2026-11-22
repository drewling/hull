use super::{
    Button, ButtonVariants, CompactionDivider, ContentBlock, MAX_HOOK_TOOL_RESULT_CHARS,
    MAX_TOOL_CARD_PATH_CHARS, MAX_TOOL_CARD_PREVIEW_CHARS, Message, Selectable,
    ToolFileCardDetails, ToolResult, TranscriptMessageKey, TranscriptRenderContext, append_content,
    bounded_text, div, inbox_question_result_for_tool_result, px, redact_embedded_urls,
    render_plain_message_row, research_result_from_content, visible_tool_error,
};
use crate::theme::ActiveHullTheme as _;
use gpui::prelude::*;
use gpui_component::scroll::ScrollableElement;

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
        ContentBlock::Text { .. } | ContentBlock::Image { .. } | ContentBlock::ToolResult(_) => {
            None
        }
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
    let (status, status_color) = tool_call_status(result, cx);
    let status_icon = match result {
        Some(result) => gpui_component::Icon::new(tool_call_status_icon(result))
            .size(px(crate::theme::ICON_SIZE))
            .text_color(status_color)
            .into_any_element(),
        None => crate::hull_spinner::hull_spinner(crate::theme::ICON_SIZE, true, cx),
    };
    let visible_status = visible_tool_call_status(result);
    let disclosure_icon = gpui_component::Icon::new(if expanded {
        gpui_component::IconName::ChevronDown
    } else {
        gpui_component::IconName::ChevronRight
    })
    .size(px(crate::theme::ICON_SIZE))
    .text_color(cx.hull_theme().text_muted);
    let id = format!(
        "transcript-tool-call-{}-{}",
        message_key.suffix(),
        call.id()
    );
    let weak = render_context.weak.clone();
    let name = if let Some(details) = &file_details {
        details.title.clone()
    } else if let Some(host) = host_name {
        format!("{host} · {tool_name}")
    } else {
        tool_name
    };
    let mut row = div()
        .w_full()
        .flex()
        .items_center()
        .gap(px(crate::theme::spacing::SM))
        .child(div().flex_none().child(status_icon))
        .child(render_tool_card_title(
            &name,
            file_details
                .as_ref()
                .and_then(|details| details.preview.as_deref()),
            cx,
        ));
    if let Some(status) = visible_status {
        row = row.child(
            div()
                .flex_none()
                .text_size(px(crate::theme::META_SIZE))
                .text_color(status_color)
                .child(status),
        );
    }
    row = row.child(div().flex_none().child(disclosure_icon));
    let mut card = div()
        .w_full()
        .px(px(crate::theme::spacing::MD))
        .py(px(crate::theme::spacing::XS))
        .child(
            Button::new(id.clone())
                .debug_selector(move || id.clone())
                .w_full()
                .ghost()
                .selected(expanded)
                .accessibility_label(format!(
                    "{} details for {name}, status {}",
                    if expanded { "Hide" } else { "Show" },
                    status
                ))
                .tooltip(if expanded {
                    "Hide tool details"
                } else {
                    "Show tool details"
                })
                .child(row)
                .on_click(move |_, _, cx| {
                    // The view or window may already be closed.
                    let _released_view = weak.update(cx, |this, cx| {
                        if !this.expanded_tool_calls.remove(&call_key) {
                            this.expanded_tool_calls.insert(call_key);
                        }
                        cx.notify();
                    });
                }),
        );
    if expanded {
        let details = tool_result_details_text(result);
        if !details.is_empty() {
            card = card.child(
                div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .pl(px(crate::theme::spacing::LG))
                    .pb(px(crate::theme::spacing::SM))
                    .child(render_tool_detail_section("Result", &details, cx)),
            );
        }
    }
    card
}

fn render_tool_card_title(name: &str, preview: Option<&str>, cx: &gpui::App) -> gpui::Div {
    let theme = cx.hull_theme();
    let title = div()
        .min_w_0()
        .flex_1()
        .flex()
        .flex_col()
        .text_left()
        .text_size(px(crate::theme::META_SIZE))
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .text_color(theme.text)
        .child(div().min_w_0().text_ellipsis().child(name.to_owned()));

    if let Some(preview) = preview {
        title.child(
            div()
                .min_w_0()
                .text_size(px(crate::theme::META_SIZE))
                .font_weight(gpui::FontWeight::NORMAL)
                .text_color(theme.text_muted)
                .text_ellipsis()
                .child(preview.to_owned()),
        )
    } else {
        title
    }
}

fn tool_call_status(result: Option<&ToolResult>, cx: &gpui::App) -> (&'static str, gpui::Rgba) {
    let theme = cx.hull_theme();
    match result.map(ToolResult::outcome) {
        Some(hull_core::ToolOutcome::Success { .. }) => ("Done", theme.status_running),
        Some(hull_core::ToolOutcome::Error { code, .. }) if code == "tool_unavailable" => {
            ("Unavailable", theme.status_error)
        }
        Some(hull_core::ToolOutcome::Error { .. }) => ("Failed", theme.status_error),
        Some(hull_core::ToolOutcome::Denied { .. }) => ("Denied", theme.status_waiting),
        Some(hull_core::ToolOutcome::Cancelled) => ("Cancelled", theme.text_muted),
        None => ("Running", theme.status_waiting),
    }
}

fn tool_call_status_icon(result: &ToolResult) -> gpui_component::IconName {
    match result.outcome() {
        hull_core::ToolOutcome::Success { .. } => gpui_component::IconName::Check,
        hull_core::ToolOutcome::Denied { .. } => gpui_component::IconName::CircleAlert,
        hull_core::ToolOutcome::Cancelled => gpui_component::IconName::CircleX,
        hull_core::ToolOutcome::Error { .. } => gpui_component::IconName::TriangleAlert,
    }
}

fn visible_tool_call_status(result: Option<&ToolResult>) -> Option<&'static str> {
    match result.map(ToolResult::outcome) {
        Some(hull_core::ToolOutcome::Error { code, .. }) if code != "tool_unavailable" => {
            Some("Failed")
        }
        Some(hull_core::ToolOutcome::Denied { .. }) => Some("Denied"),
        _ => None,
    }
}

fn render_tool_detail_section(label: &str, text: &str, cx: &gpui::App) -> gpui::Div {
    let theme = cx.hull_theme();
    let content = div()
        .w_full()
        .max_h(px(crate::theme::META_SIZE * 14.0))
        .overflow_y_scrollbar()
        .rounded(px(crate::theme::CONTROL_RADIUS))
        .bg(theme.bg)
        .px(px(crate::theme::spacing::SM))
        .py(px(crate::theme::spacing::XS))
        .text_color(theme.text)
        .child(text.to_owned());
    let content = content.text_size(px(crate::theme::BODY_SIZE));
    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(crate::theme::spacing::XS))
        .child(
            div()
                .text_size(px(crate::theme::META_SIZE))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(theme.text_muted)
                .child(label.to_owned()),
        )
        .child(content)
}

pub(in crate::transcript) fn tool_result_details_text(result: Option<&ToolResult>) -> String {
    let Some(result) = result else {
        return "Still waiting for the tool result.".to_owned();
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
    let clean = details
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
    let recipient = clean_tool_text(arguments.get("to")?, 48)?;
    let state = match (failure, success) {
        (Some(reason), _) => Some(format!("Couldn't send: {reason}")),
        (None, Some(serde_json::Value::String(message))) => Some(
            if message.contains("accepted for delivery") {
                "Queued"
            } else {
                "Sent"
            }
            .to_owned(),
        ),
        _ => None,
    };
    let excerpt = arguments
        .get("text")
        .and_then(|value| clean_tool_text(value, 60))
        .map(|excerpt| format!("\"{excerpt}\""));
    let preview = [state, excerpt]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" · ");
    Some((
        format!("Message to {recipient}"),
        (!preview.is_empty()).then_some(preview),
    ))
}

/// Text from a tool call a person can read: control and bidi characters dropped, URLs redacted,
/// bounded.
fn clean_tool_text(value: &serde_json::Value, limit: usize) -> Option<String> {
    let clean = super::without_control_and_bidi(value.as_str()?);
    let clean = redact_embedded_urls(clean.trim());
    Some(bounded_text(
        &super::credential_redaction::redact_tool_text(&clean),
        limit,
    ))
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
    let title = if is_denied {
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
    let content = if !is_success {
        None
    } else if is_write {
        call.arguments()
            .get("content")
            .and_then(serde_json::Value::as_str)
    } else {
        result.and_then(|result| match result.outcome() {
            hull_core::ToolOutcome::Success { content } => content.iter().find_map(|block| {
                if let ContentBlock::Text { text } = block {
                    Some(text.as_str())
                } else {
                    None
                }
            }),
            _ => None,
        })
    };
    let preview = preview.or_else(|| {
        content
            .filter(|text| !text.trim().is_empty())
            .and_then(|text| {
                let lines = if is_write {
                    Some(text.lines().count())
                } else {
                    read_file_preview_line_count(text)
                }?;
                let line_label = if lines == 1 { "line" } else { "lines" };
                Some(bounded_text(
                    &format!("{lines} {line_label}"),
                    MAX_TOOL_CARD_PREVIEW_CHARS,
                ))
            })
    });

    Some(ToolFileCardDetails { title, preview })
}

fn read_file_preview_line_count(text: &str) -> Option<usize> {
    let Ok(value) = serde_json::from_str::<serde_json::Value>(text) else {
        return Some(text.lines().count());
    };
    let Some(object) = value.as_object() else {
        return Some(text.lines().count());
    };
    if object
        .get("consistency")
        .and_then(serde_json::Value::as_str)
        != Some("observed_content_not_atomic_snapshot")
    {
        return Some(text.lines().count());
    }

    let complete = object
        .get("complete")
        .and_then(serde_json::Value::as_bool)?;
    let has_more = object
        .get("has_more")
        .and_then(serde_json::Value::as_bool)?;
    if !complete || has_more {
        return None;
    }
    object
        .get("text")
        .and_then(serde_json::Value::as_str)
        .map(|page_text| page_text.lines().count())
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
mod denial_status_tests {
    use super::*;

    #[gpui::test]
    fn denied_tool_card_displays_denied_label_and_waiting_color(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            cx.set_global(crate::theme::Theme::for_appearance(
                gpui::WindowAppearance::Light,
                false,
            ));
            let theme = cx.hull_theme();
            let (running_status, _) = tool_call_status(None, cx);
            assert_eq!(running_status, "Running");
            assert_eq!(visible_tool_call_status(None), None);
            let result = ToolResult::new(
                hull_core::ToolCallId::new(),
                hull_core::ToolOutcome::Denied {
                    reason: "A project rule stopped this.".to_owned(),
                },
            );

            let (status, color) = tool_call_status(Some(&result), cx);
            assert_eq!(status, "Denied");
            assert_eq!(color, theme.status_waiting);
            assert_eq!(visible_tool_call_status(Some(&result)), Some("Denied"));
            assert!(matches!(
                tool_call_status_icon(&result),
                gpui_component::IconName::CircleAlert
            ));
        });
    }

    #[test]
    fn collapsed_tool_rows_hide_success_running_unavailable_and_cancelled_words() {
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

        assert_eq!(visible_tool_call_status(Some(&completed)), None);
        assert!(matches!(
            tool_call_status_icon(&completed),
            gpui_component::IconName::Check
        ));
        assert_eq!(visible_tool_call_status(None), None);
        assert_eq!(visible_tool_call_status(Some(&unavailable)), None);
        assert!(matches!(
            tool_call_status_icon(&unavailable),
            gpui_component::IconName::TriangleAlert
        ));
        assert_eq!(visible_tool_call_status(Some(&cancelled)), None);
        assert!(matches!(
            tool_call_status_icon(&cancelled),
            gpui_component::IconName::CircleX
        ));
    }

    #[test]
    fn failed_tool_rows_keep_the_failure_word() {
        let result = ToolResult::new(
            hull_core::ToolCallId::new(),
            hull_core::ToolOutcome::Error {
                code: "fixture_error".to_owned(),
                message: "safe error".to_owned(),
            },
        );

        assert_eq!(visible_tool_call_status(Some(&result)), Some("Failed"));
        assert!(matches!(
            tool_call_status_icon(&result),
            gpui_component::IconName::TriangleAlert
        ));
    }
}
