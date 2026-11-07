use super::{
    Button, ButtonVariants, CompactionDivider, ContentBlock, MAX_HOOK_TOOL_RESULT_CHARS,
    MAX_TOOL_CARD_PATH_CHARS, MAX_TOOL_CARD_PREVIEW_CHARS, Message, Selectable, Theme,
    ToolFileCardDetails, ToolResult, TranscriptMessageKey, TranscriptRenderContext, append_content,
    bounded_text, div, inbox_question_result_for_tool_result, px, redact_embedded_urls,
    render_plain_message_row, research_result_from_content, visible_tool_error,
};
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
    let theme = render_context.theme;
    let call_key = (message_key, call.id());
    let expanded = render_context.expanded_tool_calls.contains(&call_key);
    let result = render_context
        .tool_pairs
        .results
        .get(&(message_key.run(), call.id()));
    let is_hook_tool = call.name().starts_with("hull_hook.");
    if is_hook_tool && result.is_none() {
        return div().w_full().h(px(0.)).min_h_0();
    }
    let (tool_name, host_name) = tool_call_card_name(call.name(), result);
    let file_details = tool_file_card_details(call, result);
    let (status, status_color) = tool_call_status(result, theme);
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
                    displayed_tool_call_status(result, status)
                ))
                .tooltip(if expanded {
                    "Hide tool details"
                } else {
                    "Show tool details"
                })
                .child(
                    div()
                        .w_full()
                        .flex()
                        .items_center()
                        .gap(px(crate::theme::spacing::SM))
                        .child(gpui_component::Icon::new(if expanded {
                            gpui_component::IconName::ChevronDown
                        } else {
                            gpui_component::IconName::ChevronRight
                        }))
                        .child(render_tool_card_title(
                            &name,
                            file_details
                                .as_ref()
                                .and_then(|details| details.preview.as_deref()),
                            theme,
                        ))
                        .child(
                            div()
                                .text_size(px(crate::theme::META_SIZE))
                                .text_color(status_color)
                                .child(displayed_tool_call_status(result, status)),
                        ),
                )
                .on_click(move |_, _, cx| {
                    let _ = weak.update(cx, |this, cx| {
                        if !this.expanded_tool_calls.remove(&call_key) {
                            this.expanded_tool_calls.insert(call_key);
                        }
                        cx.notify();
                    });
                }),
        );
    if expanded {
        let details = if is_hook_tool {
            hook_tool_result_details_text(result)
        } else {
            tool_result_details_text(result)
        };
        if !details.is_empty() {
            card = card.child(
                div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .pl(px(crate::theme::spacing::LG))
                    .pb(px(crate::theme::spacing::SM))
                    .child(render_tool_detail_section("Result", &details, theme)),
            );
        }
    }
    card
}

fn render_tool_card_title(name: &str, preview: Option<&str>, theme: &Theme) -> gpui::Div {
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

fn tool_call_status(result: Option<&ToolResult>, theme: &Theme) -> (&'static str, gpui::Rgba) {
    match result.map(ToolResult::outcome) {
        Some(hull_core::ToolOutcome::Success { .. }) => ("Done", theme.status_running),
        Some(hull_core::ToolOutcome::Error { code, .. }) if code == "tool_unavailable" => {
            ("Unavailable", theme.status_error)
        }
        Some(hull_core::ToolOutcome::Error { .. }) => ("Failed", theme.status_error),
        Some(hull_core::ToolOutcome::Denied { .. }) => ("Blocked", theme.status_waiting),
        Some(hull_core::ToolOutcome::Unknown { .. }) => ("Unavailable", theme.status_waiting),
        Some(hull_core::ToolOutcome::Cancelled) => ("Cancelled", theme.text_muted),
        None => ("Running", theme.status_waiting),
    }
}

fn render_tool_detail_section(label: &str, text: &str, theme: &Theme) -> gpui::Div {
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
    if let Some(inbox_question) = inbox_question_result_for_tool_result(result) {
        let details = format!("{}\n{}", inbox_question.summary, inbox_question.details);
        let redacted = redact_embedded_urls(&details);
        return bounded_text(&redacted, MAX_HOOK_TOOL_RESULT_CHARS);
    }
    let details = match result.outcome() {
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
        hull_core::ToolOutcome::Denied { .. } => {
            tool_denial_message(result).unwrap_or_else(|| "Tool denied".to_owned())
        }
        hull_core::ToolOutcome::Unknown { reason } => format!("Unavailable: {reason}"),
        hull_core::ToolOutcome::Cancelled => "Tool call was cancelled.".to_owned(),
    };
    let redacted = redact_embedded_urls(&details);
    bounded_text(&redacted, MAX_HOOK_TOOL_RESULT_CHARS)
}

pub(in crate::transcript) fn hook_tool_result_details_text(result: Option<&ToolResult>) -> String {
    let Some(result) = result else {
        return tool_result_details_text(None);
    };
    let text = match result.outcome() {
        hull_core::ToolOutcome::Success { content } => {
            if let Some(research_result) = research_result_from_content(content) {
                research_result.copy_text()
            } else {
                content
                    .iter()
                    .filter_map(|block| match block {
                        ContentBlock::Text { text } if !text.trim().is_empty() => {
                            Some(text.as_str())
                        }
                        _ => None,
                    })
                    .collect::<Vec<_>>()
                    .join("\n")
            }
        }
        hull_core::ToolOutcome::Error { code, message } => {
            let message = visible_tool_error(code, message);
            if message.trim().is_empty() {
                return String::new();
            }
            format!("Error: {message}")
        }
        hull_core::ToolOutcome::Denied { reason } => {
            if reason.trim().is_empty() {
                return String::new();
            }
            format!("Tool denied: {reason}")
        }
        hull_core::ToolOutcome::Unknown { reason } => {
            if reason.trim().is_empty() {
                return String::new();
            }
            format!("Unavailable: {reason}")
        }
        hull_core::ToolOutcome::Cancelled => return String::new(),
    };
    if text.trim().is_empty() || text == "Completed without output" {
        return String::new();
    }
    let bounded = bounded_text(&text, MAX_HOOK_TOOL_RESULT_CHARS);
    bounded_text(&redact_embedded_urls(&bounded), MAX_HOOK_TOOL_RESULT_CHARS)
}

pub(in crate::transcript) fn tool_denial_message(result: &ToolResult) -> Option<String> {
    match result.outcome() {
        hull_core::ToolOutcome::Denied { reason } => {
            Some(format!("Tool denied: {}", redact_embedded_urls(reason)))
        }
        _ => None,
    }
}

pub(in crate::transcript) fn decode_provider_tool_name(name: &str) -> Option<String> {
    if name.starts_with("hull_hook.") {
        return Some(name.to_owned());
    }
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

pub(in crate::transcript) fn tool_call_card_name(
    name: &str,
    result: Option<&ToolResult>,
) -> (String, Option<String>) {
    if name.starts_with("hull_hook.") {
        if matches!(
            result.map(ToolResult::outcome),
            Some(hull_core::ToolOutcome::Denied { .. })
        ) {
            ("Tool denied".to_owned(), None)
        } else {
            ("Result".to_owned(), None)
        }
    } else {
        tool_name_display(name)
    }
}

pub(in crate::transcript) fn tool_file_card_details(
    call: &hull_core::ToolCall,
    result: Option<&ToolResult>,
) -> Option<ToolFileCardDetails> {
    let decoded_name = decode_provider_tool_name(call.name())?;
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
    let path = bounded_text(
        &redact_embedded_urls(path.as_str()),
        MAX_TOOL_CARD_PATH_CHARS,
    );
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

fn displayed_tool_call_status(result: Option<&ToolResult>, status: &'static str) -> &'static str {
    if matches!(
        result.map(ToolResult::outcome),
        Some(hull_core::ToolOutcome::Denied { .. })
    ) {
        "Denied"
    } else {
        status
    }
}

#[cfg(test)]
mod denial_status_tests {
    use super::*;

    #[test]
    fn denied_tool_card_displays_denied_label_and_waiting_color() {
        let theme = Theme::for_appearance(gpui::WindowAppearance::Light, false);
        let result = ToolResult::new(
            hull_core::ToolCallId::new(),
            None,
            hull_core::ToolOutcome::Denied {
                reason: "A project rule stopped this.".to_owned(),
            },
        );

        let (status, color) = tool_call_status(Some(&result), &theme);
        assert_eq!(displayed_tool_call_status(Some(&result), status), "Denied");
        assert_eq!(color, theme.status_waiting);
    }
}
