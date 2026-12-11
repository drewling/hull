use super::{
    Button, ContentBlock, MAX_FETCH_PREVIEW_CHARS, Message, Role, Selectable, ToolResult,
    TranscriptMessageKey, TranscriptView, bounded_text, div, px, redact_embedded_urls,
};
use crate::theme::ActiveHullTheme as _;
use gpui::prelude::*;

const MAX_RESEARCH_RESULTS: usize = 20;
const MAX_SEARCH_ATTEMPTS: usize = 8;
const MAX_RESEARCH_TEXT_CHARS: usize = 480;
const MAX_FETCH_PREVIEW_LINES: usize = 12;

#[derive(Clone, Debug, Eq, PartialEq)]
pub(in crate::transcript) struct ResearchTranscript {
    pub(in crate::transcript) summary: String,
    pub(in crate::transcript) details: Vec<String>,
}

impl ResearchTranscript {
    pub(in crate::transcript) fn copy_text(&self) -> String {
        std::iter::once(self.summary.clone())
            .chain(self.details.clone())
            .collect::<Vec<_>>()
            .join("\n")
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(in crate::transcript) struct InboxQuestionTranscript {
    pub(in crate::transcript) decision: Option<hull_core::DecisionId>,
    pub(in crate::transcript) summary: &'static str,
    pub(in crate::transcript) details: String,
}

pub(in crate::transcript) fn research_result_for_message(
    message: &Message,
) -> Option<ResearchTranscript> {
    let [ContentBlock::ToolResult(result)] = message.content() else {
        return None;
    };
    let hull_core::ToolOutcome::Success { content } = result.outcome() else {
        return None;
    };
    research_result_from_content(content)
}

pub(in crate::transcript) fn inbox_question_result_for_message(
    message: &Message,
) -> Option<InboxQuestionTranscript> {
    if message.role() != Role::Tool {
        return None;
    }
    let [ContentBlock::ToolResult(result)] = message.content() else {
        return None;
    };
    inbox_question_result_for_tool_result(result)
}

pub(in crate::transcript) fn inbox_question_result_for_tool_result(
    result: &ToolResult,
) -> Option<InboxQuestionTranscript> {
    let hull_core::ToolOutcome::Success { content } = result.outcome() else {
        return None;
    };
    let [ContentBlock::Text { text }] = content.as_slice() else {
        return None;
    };
    let value = serde_json::from_str::<serde_json::Value>(text).ok()?;
    let object = value.as_object()?;
    let decision_id = object
        .get("decision_id")
        .and_then(serde_json::Value::as_str)?;
    if decision_id.is_empty()
        || object.get("outcome").and_then(serde_json::Value::as_str) != Some("recorded")
    {
        return None;
    }

    Some(InboxQuestionTranscript {
        decision: uuid::Uuid::parse_str(decision_id)
            .ok()
            .map(hull_core::DecisionId::from_uuid),
        summary: "Inbox question recorded",
        details: "Ready for review in Inbox.".to_owned(),
    })
}

pub(super) fn research_result_from_content(content: &[ContentBlock]) -> Option<ResearchTranscript> {
    let [ContentBlock::Text { text }] = content else {
        return None;
    };
    research_result_from_json(text)
}

pub(in crate::transcript) fn research_result_from_json(text: &str) -> Option<ResearchTranscript> {
    let value = serde_json::from_str::<serde_json::Value>(text).ok()?;
    let object = value.as_object()?;
    let status = object.get("status").and_then(serde_json::Value::as_str);

    research_search_result_from_object(object, status)
        .or_else(|| research_fetch_result_from_object(object, status))
        .map(|mut result| {
            result.summary = super::credential_redaction::redact_tool_text(&result.summary);
            for detail in &mut result.details {
                *detail = super::credential_redaction::redact_tool_text(detail);
            }
            result
        })
}

fn research_search_result_from_object(
    object: &serde_json::Map<String, serde_json::Value>,
    status: Option<&str>,
) -> Option<ResearchTranscript> {
    let status = status?;
    let is_search_result = object.contains_key("query")
        && object
            .get("content_notice")
            .and_then(serde_json::Value::as_str)
            .is_some()
        && object
            .get("attempts")
            .and_then(serde_json::Value::as_array)
            .is_some()
        && object
            .get("results")
            .and_then(serde_json::Value::as_array)
            .is_some();
    if !is_search_result {
        return None;
    }

    let results = object
        .get("results")
        .and_then(serde_json::Value::as_array)?;
    let attempts = object
        .get("attempts")
        .and_then(serde_json::Value::as_array)?;
    let (mut details, result_count) = research_search_result_details(results);
    let summary = research_search_result_summary(status, result_count, &mut details);
    let attempt_details = research_search_attempt_details(attempts);
    let state_detail_count = if result_count == 0
        || status == "partial"
        || !matches!(status, "empty" | "success" | "unavailable")
    {
        1.min(details.len())
    } else {
        0
    };
    details.splice(state_detail_count..state_detail_count, attempt_details);
    Some(ResearchTranscript { summary, details })
}

fn research_search_attempt_details(attempts: &[serde_json::Value]) -> Vec<String> {
    attempts
        .iter()
        .take(MAX_SEARCH_ATTEMPTS)
        .filter_map(|attempt| {
            let attempt = attempt.as_object()?;
            let provider = attempt
                .get("provider")
                .and_then(serde_json::Value::as_str)?;
            let reason = attempt.get("reason").and_then(serde_json::Value::as_str)?;
            let provider = match provider {
                "anthropic" => "Anthropic",
                "exa" => "Exa",
                "firecrawl" => "Firecrawl",
                "parallel" => "Parallel",
                "openai" => "OpenAI",
                "tavily" => "Tavily",
                _ => "Search provider",
            };
            let detail = match reason {
                "credential_unavailable" => {
                    format!("{provider} could not authenticate the search request.")
                }
                "credential_rejected" => {
                    format!("{provider} rejected its configured credential.")
                }
                "empty_results" => format!("{provider} returned no results."),
                "invalid_results" => {
                    format!("Some {provider} results could not be used.")
                }
                "native_search_unsupported" => {
                    format!("{provider} does not support native web search.")
                }
                "keyless_refused" => {
                    format!("{provider} refused a keyless search. Add a key in Settings > Tools.")
                }
                "no_key" => format!("{provider} was skipped because no key is saved."),
                "provider_unavailable" => format!("{provider} is unavailable."),
                "request_rejected" => format!("{provider} rejected the search request."),
                "rate_limited" => format!("{provider} temporarily rate limited the search."),
                "rate_limited_cooldown" => {
                    format!("{provider} was skipped after a recent rate limit.")
                }
                "configuration_invalid" => "Search configuration is invalid.".to_owned(),
                _ => return None,
            };
            Some(detail)
        })
        .collect()
}

fn research_search_result_details(results: &[serde_json::Value]) -> (Vec<String>, usize) {
    let mut details = Vec::new();
    let mut result_count = 0;
    for result in results.iter().take(MAX_RESEARCH_RESULTS) {
        let Some(result) = result.as_object() else {
            continue;
        };
        let title = result
            .get("title")
            .and_then(serde_json::Value::as_str)
            .map(|value| bounded_text(&redact_embedded_urls(value), MAX_RESEARCH_TEXT_CHARS))
            .unwrap_or_default();
        let provider = result
            .get("provider")
            .and_then(serde_json::Value::as_str)
            .map(|value| bounded_text(&redact_embedded_urls(value), 40))
            .unwrap_or_default();
        let snippet = result
            .get("snippet")
            .and_then(serde_json::Value::as_str)
            .map(|value| bounded_text(&redact_embedded_urls(value), MAX_RESEARCH_TEXT_CHARS))
            .unwrap_or_default();
        if title.is_empty() && provider.is_empty() && snippet.is_empty() {
            continue;
        }
        result_count += 1;
        if !title.is_empty() {
            details.push(title);
        }
        if !provider.is_empty() {
            details.push(format!("Source: {provider}"));
        }
        if !snippet.is_empty() {
            details.push(snippet);
        }
    }

    (details, result_count)
}

fn research_search_result_summary(
    status: &str,
    result_count: usize,
    details: &mut Vec<String>,
) -> String {
    let summary = match status {
        "success" | "partial" if result_count > 0 => {
            format!(
                "Web search · {result_count} result{}",
                if result_count == 1 { "" } else { "s" }
            )
        }
        "empty" | "success" | "partial" => "Web search · no results".to_owned(),
        _ => "Web search unavailable".to_owned(),
    };
    if details.is_empty() {
        details.push(match status {
            "unavailable" => "Search is unavailable. No results are available.".to_owned(),
            "partial" => "Some sources were unavailable, and no results were returned.".to_owned(),
            status if status != "empty" && status != "success" => {
                "The saved search status is unavailable.".to_owned()
            }
            _ => "No results were found.".to_owned(),
        });
    } else if status == "partial" {
        details.insert(
            0,
            "Partial results. Some sources were unavailable.".to_owned(),
        );
    } else if !matches!(status, "empty" | "success" | "unavailable") {
        details.insert(
            0,
            "Search status is unavailable. Saved results follow.".to_owned(),
        );
    }
    summary
}

fn research_fetch_result_from_object(
    object: &serde_json::Map<String, serde_json::Value>,
    status: Option<&str>,
) -> Option<ResearchTranscript> {
    let status = status?;
    let is_fetch_result = [
        "original_url",
        "final_url",
        "retrieved_at",
        "content_type",
        "markdown",
    ]
    .into_iter()
    .all(|field| {
        object
            .get(field)
            .and_then(serde_json::Value::as_str)
            .is_some()
    }) && object
        .get("truncated")
        .and_then(serde_json::Value::as_bool)
        .is_some();
    if !is_fetch_result {
        return None;
    }

    let content_type = object
        .get("content_type")
        .and_then(serde_json::Value::as_str)
        .map(|value| bounded_text(&redact_embedded_urls(value), 80))
        .unwrap_or_default();
    let markdown = object
        .get("markdown")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default();
    if status != "ok" {
        return Some(ResearchTranscript {
            summary: "Web fetch unavailable".to_owned(),
            details: vec!["The fetched page result is unavailable.".to_owned()],
        });
    }
    let safe_markdown = redact_embedded_urls(markdown);
    let mut lines = safe_markdown.lines();
    let leading_lines = lines
        .by_ref()
        .take(MAX_FETCH_PREVIEW_LINES)
        .collect::<Vec<_>>()
        .join("\n");
    let preview = bounded_text(&leading_lines, MAX_FETCH_PREVIEW_CHARS);
    let preview_shortened = lines.next().is_some() || preview != leading_lines;
    let mut details = Vec::new();
    if !content_type.is_empty() {
        details.push(format!("Content type: {content_type}"));
    }
    if object
        .get("truncated")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false)
    {
        details.push("The fetched page content was truncated.".to_owned());
    } else if preview_shortened {
        details.push("The transcript shows a shortened preview.".to_owned());
    }
    details.push(if preview.is_empty() {
        "The fetched page had no readable text.".to_owned()
    } else {
        preview
    });
    Some(ResearchTranscript {
        summary: "Web fetch".to_owned(),
        details,
    })
}

pub(super) fn result_details_button(
    key: TranscriptMessageKey,
    id_prefix: &str,
    summary: &str,
    details_label: &str,
    expanded: bool,
    weak: &gpui::WeakEntity<TranscriptView>,
    cx: &gpui::App,
) -> Button {
    let theme = cx.hull_theme();
    let id = format!("transcript-{id_prefix}-toggle-{}", key.suffix());
    crate::components::action_button(
        id.clone(),
        crate::components::ActionVariant::Quiet,
        crate::components::ActionSize::Small,
    )
    .debug_selector(move || id.clone())
    .label(summary.to_owned())
    .accessibility_label(format!(
        "{} {details_label} for {summary}",
        if expanded { "Hide" } else { "Show" },
    ))
    .toggled(expanded)
    .selected(expanded)
    .when(expanded, |button| button.bg(theme.selected))
    .font_family("monospace")
    .on_click({
        let weak = weak.clone();
        move |event, _, cx| {
            // The view or window may already be closed.
            weak.update(cx, |this, cx| {
                if event.click_count() == 0 {
                    return;
                }
                let was_expanded = this.expanded_message_details.contains(&key);
                if was_expanded {
                    this.expanded_message_details.remove(&key);
                } else {
                    this.expanded_message_details.insert(key);
                }
                cx.notify();
            })
            .ok();
        }
    })
}

pub(super) fn render_inbox_question_details(
    result: &InboxQuestionTranscript,
    expanded: bool,
    cx: &gpui::App,
) -> gpui::Div {
    let theme = cx.hull_theme();
    let mut content = div().w_full();
    if expanded {
        content = content.child(
            div()
                .w_full()
                .text_size(px(crate::theme::BODY_SIZE))
                .text_color(theme.text_muted)
                .child(result.details.clone()),
        );
    }
    content
}

pub(super) fn render_research_result_details(
    result: &ResearchTranscript,
    expanded: bool,
    cx: &gpui::App,
) -> gpui::Div {
    let theme = cx.hull_theme();
    let details = &result.details;
    let mut content = div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(crate::theme::spacing::XS));
    if expanded {
        for (index, line) in details.iter().enumerate() {
            content = content.child(
                div()
                    .w_full()
                    .text_size(px(if index == 0 {
                        crate::theme::BODY_SIZE
                    } else {
                        crate::theme::META_SIZE
                    }))
                    .text_color(if index == 0 {
                        theme.text
                    } else {
                        theme.text_muted
                    })
                    .child(line.clone()),
            );
        }
    }
    content
}
