mod row;

use super::{
    CompactionDivider, ContentBlock, MAX_HOOK_TOOL_RESULT_CHARS, MAX_TOOL_CARD_PATH_CHARS,
    MAX_TOOL_CARD_PREVIEW_CHARS, Message, ToolFileCardDetails, ToolResult, TranscriptMessageKey,
    TranscriptRenderContext, append_content, bounded_text, div,
    inbox_question_result_for_tool_result, px, redact_embedded_urls, render_plain_message_row,
    research_result_from_content, visible_tool_error,
};
use crate::theme::ActiveHullTheme as _;
use gpui::prelude::*;
use gpui_component::ActiveTheme as _;

/// How long closing tool details stay mounted: `spring_control` (180 ms perceptual) settles
/// within its epsilon by then.
const TOOL_DETAILS_CLOSE: std::time::Duration = std::time::Duration::from_millis(300);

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
    let disclosure = render_context.expanded_tool_calls.get(&call_key).copied();
    let expanded = disclosure == Some(true);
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
    let research = match result.map(ToolResult::outcome) {
        Some(hull_core::ToolOutcome::Success { content }) => research_result_from_content(content),
        _ => None,
    };
    let unavailable = research
        .as_ref()
        .is_some_and(|research| research.summary.ends_with("unavailable"));
    let name = if let Some(details) = &file_details {
        details.title.clone()
    } else if let Some(research) = &research {
        research.summary.clone()
    } else if let Some(summary) = row::skill_call_title(call, result) {
        summary
    } else if let Some(host) = host_name {
        format!("{host} · {display_tool_name}")
    } else {
        display_tool_name
    };
    let collapsed_success = !expanded
        && !unavailable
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
    let open_recipient = message_success
        .then(|| handoff_target(call, result))
        .flatten()
        .zip(handoff_recipient(result))
        .map(|((project, seat, task), recipient)| {
            let weak = weak.clone();
            let label = format!("Open {recipient}");
            crate::components::action_button(
                format!("{id}-open-recipient"),
                crate::components::ActionVariant::Quiet,
                crate::components::ActionSize::Small,
            )
            .icon(gpui_component::Icon::new(
                gpui_kit::assets::IconName::ArrowUpRight,
            ))
            .label(label.clone())
            .accessibility_label(label)
            .on_click(move |_, _, cx| {
                cx.stop_propagation();
                // The view or window may already be closed.
                let _released_view = weak.update(cx, |_, cx| {
                    cx.emit(super::super::TranscriptEvent::OpenSeatRequested {
                        project,
                        seat,
                        task,
                    });
                });
            })
            .into_any_element()
        });
    let row = if collapsed_success || message_success || expanded_count {
        row::render_collapsed_success_tool_row(
            &format!("{:?}", call_key),
            &name,
            count,
            expanded,
            open_recipient,
            cx,
        )
    } else {
        row::render_tool_call_row(
            &format!("{:?}", call_key),
            &name,
            file_details.as_ref(),
            result,
            expanded,
            cx,
        )
    };
    let action = if expanded { "Hide" } else { "Show" };
    let accessible_title = visible_tool_call_title(&name, result);
    let accessibility_label = if failed_or_denied {
        format!("{action} details for {accessible_title}")
    } else {
        format!("{action} details for {accessible_title}, status {status}")
    };
    let button =
        crate::components::variant_button(id.clone(), crate::components::ActionVariant::Quiet)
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
                    let Some(index) = this.rows.iter().position(|row| {
                        row.key() == message_key
                            && row.message().content().iter().any(|block| {
                                matches!(block, ContentBlock::ToolCall(call) if call.id() == call_key.1)
                            })
                    }) else {
                        return;
                    };
                    let open = this.expanded_tool_calls.get(&call_key) != Some(&true);
                    this.expanded_tool_calls.insert(call_key, open);
                    if !open {
                        // Keep the details mounted while they spring shut, then drop them.
                        cx.spawn(async move |this, cx| {
                            cx.background_executor().timer(TOOL_DETAILS_CLOSE).await;
                            // The view may already be closed.
                            this.update(cx, |this, cx| {
                                if this.expanded_tool_calls.get(&call_key) == Some(&false) {
                                    this.expanded_tool_calls.remove(&call_key);
                                    cx.notify();
                                }
                            })
                            .ok();
                        })
                        .detach();
                    }
                    this.list.pause_following_tail();
                    // Only this row changes height; remeasuring every row stalls a long chat.
                    this.list.remeasure_items(index..index + 1);
                    cx.notify();
                });
            });
    let button = button
        .w_full()
        .min_w_0()
        .h(px(crate::theme::LIST_ROW_HEIGHT))
        .px(px(crate::theme::spacing::XS));
    // Same inset as message text, so a row's edges line up with the text around it.
    let mut card = div()
        .w_full()
        .min_w_0()
        .px(px(crate::theme::spacing::MD))
        .py(px(crate::theme::spacing::XS))
        .child(button);
    if disclosure.is_some() {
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
            let result_card = div()
                .w_full()
                .min_w_0()
                .mt(px(crate::theme::spacing::XS))
                .pb(px(crate::theme::spacing::XS))
                .child(result_block);
            card = card.child(
                crate::components::DisclosureReveal::new(
                    gpui::ElementId::Name(format!("tool-details-{}", call.id()).into()),
                    result_card,
                )
                .open(expanded),
            );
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
    let prose = message || is_failure_or_denied(result);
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
        .line_height(px(if prose {
            crate::theme::BODY_LINE_HEIGHT
        } else {
            crate::theme::META_LINE_HEIGHT
        }))
        .font_weight(gpui::FontWeight::NORMAL)
        .text_color(theme.text);
    if prose {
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

/// The recipient a successful `send_message` names: its project, seat and the task it started.
fn handoff_target(
    call: &hull_core::ToolCall,
    result: Option<&ToolResult>,
) -> Option<(
    Option<hull_core::ProjectId>,
    hull_core::SeatId,
    Option<hull_core::TaskId>,
)> {
    let hull_core::ToolOutcome::Success { content } = result?.outcome() else {
        return None;
    };
    let text = content.iter().find_map(|block| match block {
        ContentBlock::Text { text } => Some(text.as_str()),
        _ => None,
    })?;
    let uuid = |value: &str| uuid::Uuid::parse_str(value).ok();
    if let Ok(receipt) = serde_json::from_str::<serde_json::Value>(text) {
        let seat = receipt
            .get("seat")
            .and_then(serde_json::Value::as_str)
            .and_then(uuid)
            .map(hull_core::SeatId::from_uuid)?;
        let project = receipt
            .get("project")
            .and_then(serde_json::Value::as_str)
            .and_then(uuid)
            .map(hull_core::ProjectId::from_uuid);
        let task = receipt
            .get("task")
            .and_then(serde_json::Value::as_str)
            .and_then(uuid)
            .map(hull_core::TaskId::from_uuid);
        return Some((project, seat, task));
    }
    let ids = text
        .strip_prefix("Message accepted for delivery to ")?
        .rsplit_once(" (seat ")?
        .1
        .split_once(')')?
        .0;
    let mut parts = ids.split(", ");
    let seat = hull_core::SeatId::from_uuid(uuid(parts.next()?)?);
    let (mut project, mut task) = (None, None);
    for part in parts {
        if let Some(value) = part.strip_prefix("project ") {
            project = Some(hull_core::ProjectId::from_uuid(uuid(value)?));
        } else if let Some(value) = part.strip_prefix("task ") {
            task = Some(hull_core::TaskId::from_uuid(uuid(value)?));
        }
    }
    if project.is_none() {
        project = call
            .arguments()
            .get("project_id")
            .and_then(serde_json::Value::as_str)
            .and_then(uuid)
            .map(hull_core::ProjectId::from_uuid);
    }
    Some((project, seat, task))
}

fn handoff_recipient(result: Option<&ToolResult>) -> Option<String> {
    let hull_core::ToolOutcome::Success { content } = result?.outcome() else {
        return None;
    };
    let text = content.iter().find_map(|block| match block {
        ContentBlock::Text { text } => Some(text.as_str()),
        _ => None,
    })?;
    serde_json::from_str::<serde_json::Value>(text)
        .ok()
        .and_then(|receipt| receipt.get("recipient")?.as_str().map(str::to_owned))
        .or_else(|| {
            text.strip_prefix("Message accepted for delivery to ")
                .and_then(|message| message.rsplit_once(" (seat "))
                .map(|(recipient, _)| recipient.to_owned())
        })
}

fn send_message_summary(
    arguments: &serde_json::Value,
    success: Option<&serde_json::Value>,
    failure: Option<&str>,
) -> Option<(String, Option<String>)> {
    let message = success.and_then(serde_json::Value::as_str);
    let receipt_recipient = success
        .and_then(|value| value.get("recipient"))
        .and_then(serde_json::Value::as_str);
    let queued_recipient = message
        .and_then(|message| message.strip_prefix("Message accepted for delivery to "))
        .and_then(|message| message.rsplit_once(" (seat "))
        .map(|(name, _)| name);
    let sent_recipient = message.and_then(|message| message.strip_prefix("Message sent to "));
    let recipient = arguments
        .get("to")
        .and_then(serde_json::Value::as_str)
        .or(receipt_recipient)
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
    let state = failure.map(|reason| format!("Couldn't send: {reason}"));
    let sent =
        receipt_recipient.is_some() || queued_recipient.is_some() || sent_recipient.is_some();
    let excerpt = arguments
        .get("text")
        .and_then(serde_json::Value::as_str)
        .map(|value| clean_tool_text(value, 60))
        .map(|excerpt| format!("\"{excerpt}\""));
    let title = if sent && state.is_none() {
        format!("Sent to {recipient}")
    } else {
        format!("Message to {recipient}")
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
    use super::clean_tool_output;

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
}
