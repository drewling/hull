use super::{
    Button, ContentBlock, MAX_FETCH_PREVIEW_CHARS, Message, Role, Selectable, ToolResult,
    TranscriptMessageKey, TranscriptView, bounded_text, div, px, redact_embedded_urls,
};
use crate::theme::ActiveHullTheme as _;
use gpui::prelude::*;

const MAX_RESEARCH_RESULTS: usize = 20;
const MAX_SEARCH_ATTEMPTS: usize = 8;
const MAX_RESEARCH_TEXT_CHARS: usize = 480;

#[derive(Clone, Debug, Eq, PartialEq)]
pub(in crate::transcript) struct ResearchTranscript {
    pub(in crate::transcript) summary: String,
    pub(in crate::transcript) details: Vec<ResearchLine>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(in crate::transcript) struct ResearchLine {
    pub(in crate::transcript) text: String,
    /// Where an explicit click on the line leads; only [`public_link`] sets it.
    pub(in crate::transcript) link: Option<String>,
    /// A result's title, set apart from the lines that describe it.
    pub(in crate::transcript) title: bool,
}

impl From<String> for ResearchLine {
    fn from(text: String) -> Self {
        Self {
            text,
            link: None,
            title: false,
        }
    }
}

impl ResearchTranscript {
    pub(in crate::transcript) fn copy_text(&self) -> String {
        std::iter::once(self.summary.clone())
            .chain(self.details.iter().map(|line| line.text.clone()))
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
            for line in &mut result.details {
                line.text = super::credential_redaction::redact_tool_text(&line.text);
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
    let (mut details, result_count, providers) = research_search_result_details(results);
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
    details.splice(
        state_detail_count..state_detail_count,
        attempt_details.into_iter().map(ResearchLine::from),
    );
    if !providers.is_empty() {
        details.push(format!("Searched with {}", providers.join(", ")).into());
    }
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
            let provider = provider_name(provider);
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
                    format!(
                        "{provider} refused a keyless search. Add a key in Settings > Web search."
                    )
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

fn provider_name(provider: &str) -> &'static str {
    match provider {
        "anthropic" => "Anthropic",
        "exa" => "Exa",
        "firecrawl" => "Firecrawl",
        "parallel" => "Parallel",
        "openai" => "OpenAI",
        "tavily" => "Tavily",
        _ => "Search provider",
    }
}

/// Each result's title and domain, the number of results and who returned them.
fn research_search_result_details(
    results: &[serde_json::Value],
) -> (Vec<ResearchLine>, usize, Vec<&'static str>) {
    let mut details = Vec::new();
    let mut result_count = 0;
    let mut providers = Vec::new();
    for result in results.iter().take(MAX_RESEARCH_RESULTS) {
        let Some(result) = result.as_object() else {
            continue;
        };
        let field = |name| {
            result
                .get(name)
                .and_then(serde_json::Value::as_str)
                .map(str::trim)
                .unwrap_or_default()
        };
        let url = url::Url::parse(field("url")).ok();
        let domain = url.as_ref().and_then(public_domain).unwrap_or_default();
        // A title that is only an address says no more than the domain.
        let title = Some(field("title"))
            .filter(|title| !is_address(title))
            .map(|title| bounded_text(&redact_search_text(title), MAX_RESEARCH_TEXT_CHARS))
            .unwrap_or_default();
        let snippet = bounded_text(
            &redact_search_text(field("snippet")),
            MAX_RESEARCH_TEXT_CHARS,
        );
        let heading = if title.is_empty() { &domain } else { &title };
        if heading.is_empty() && snippet.is_empty() {
            continue;
        }
        result_count += 1;
        let provider = field("provider");
        if !provider.is_empty() && !providers.contains(&provider_name(provider)) {
            providers.push(provider_name(provider));
        }
        if !heading.is_empty() {
            details.push(ResearchLine {
                text: heading.clone(),
                link: url.and_then(public_link),
                title: true,
            });
        }
        if !title.is_empty() && !domain.is_empty() {
            details.push(domain.into());
        }
        if !snippet.is_empty() {
            details.push(snippet.into());
        }
    }

    (details, result_count, providers)
}

/// An address written without `https://`: the byte its host starts at, and how it parses.
fn schemeless_address(word: &str) -> Option<(usize, url::Url)> {
    let head = &word[..word.find(['/', '?', '#'])?];
    let head = head
        .rsplit_once(':')
        .filter(|(_, port)| port.bytes().all(|byte| byte.is_ascii_digit()))
        .map_or(head, |(head, _)| head);
    let start = head
        .char_indices()
        .rev()
        .find(|(_, c)| !(c.is_alphanumeric() || matches!(c, '.' | '-')))
        .map_or(0, |(index, c)| index + c.len_utf8());
    let (_, suffix) = head[start..].rsplit_once('.')?;
    if suffix.len() < 2 || !suffix.chars().all(char::is_alphabetic) {
        return None;
    }
    let url = url::Url::parse(&format!("https://{}", &word[start..])).ok()?;
    Some((start, url))
}

fn is_address(title: &str) -> bool {
    !title.contains(char::is_whitespace)
        && (title.starts_with("www.")
            || super::find_url_scheme(title).is_some_and(|(start, _)| start == 0)
            || schemeless_address(title.trim_start_matches('/')).is_some())
}

/// Removes web addresses, including ones without a scheme that carry a query, fragment or login.
fn redact_search_text(text: &str) -> String {
    let text = text
        .split('\n')
        .map(crate::format::without_control_and_bidi)
        .collect::<Vec<_>>()
        .join("\n");
    redact_embedded_urls(&text)
        .split_inclusive(char::is_whitespace)
        .map(|spaced| {
            let word = spaced.trim_end();
            let space = &spaced[word.len()..];
            if word
                .split_once('@')
                .is_some_and(|(login, _)| login.contains(':'))
            {
                return format!("[URL redacted]{space}");
            }
            match schemeless_address(word) {
                Some((start, url))
                    if url.query().is_some_and(|query| !query.is_empty())
                        || url.fragment().is_some_and(|fragment| !fragment.is_empty()) =>
                {
                    format!("{}[URL redacted]{space}", &word[..start])
                }
                _ => spaced.to_owned(),
            }
        })
        .collect()
}

/// The host of a web address, unless it is a number or a name kept for local networks. This reads
/// the name only and does not establish that it resolves publicly.
fn public_domain(url: &url::Url) -> Option<String> {
    let Some(url::Host::Domain(host)) = url.host() else {
        return None;
    };
    let host = host.trim_end_matches('.');
    let (_, suffix) = host.rsplit_once('.')?;
    let local = [
        "arpa",
        "corp",
        "home",
        "internal",
        "intranet",
        "lan",
        "local",
        "localdomain",
        "localhost",
        "test",
    ];
    (matches!(url.scheme(), "http" | "https") && !local.contains(&suffix)).then(|| host.to_owned())
}

/// Query parameters that only choose what a public page shows. Any other may grant access.
fn plain_parameter(name: &str) -> bool {
    name.starts_with("utm_")
        || ["hl", "id", "lang", "list", "p", "page", "q", "tab", "v"].contains(&name)
}

/// The address a click may open: public HTTPS without credentials or unrecognized parameters,
/// and never its fragment.
fn public_link(mut url: url::Url) -> Option<String> {
    url.set_fragment(None);
    let decoded = percent_encoding::percent_decode_str(url.as_str())
        .decode_utf8()
        .ok()?;
    let safe = url.scheme() == "https"
        && public_domain(&url).is_some()
        && url.username().is_empty()
        && url.password().is_none()
        && crate::format::without_control_and_bidi(&decoded) == decoded
        && url.query_pairs().all(|(name, _)| plain_parameter(&name));
    safe.then(|| url.into())
}

fn research_search_result_summary(
    status: &str,
    result_count: usize,
    details: &mut Vec<ResearchLine>,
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
        details.push(
            match status {
                "unavailable" => "Search is unavailable. No results are available.".to_owned(),
                "partial" => {
                    "Some sources were unavailable, and no results were returned.".to_owned()
                }
                status if status != "empty" && status != "success" => {
                    "The saved search status is unavailable.".to_owned()
                }
                _ => "No results were found.".to_owned(),
            }
            .into(),
        );
    } else if status == "partial" {
        details.insert(
            0,
            "Partial results. Some sources were unavailable."
                .to_owned()
                .into(),
        );
    } else if !matches!(status, "empty" | "success" | "unavailable") {
        details.insert(
            0,
            "Search status is unavailable. Saved results follow."
                .to_owned()
                .into(),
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
        .is_some()
        && object
            .get("redirects")
            .and_then(serde_json::Value::as_array)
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
            details: vec!["The fetched page result is unavailable.".to_owned().into()],
        });
    }
    let preview = bounded_text(&redact_embedded_urls(markdown), MAX_FETCH_PREVIEW_CHARS);
    let mut details = Vec::new();
    if !content_type.is_empty() {
        details.push(format!("Content type: {content_type}"));
    }
    details.push(if preview.is_empty() {
        "The fetched page had no readable text.".to_owned()
    } else {
        preview
    });
    if object
        .get("truncated")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false)
    {
        details.push("The fetched page content was truncated.".to_owned());
    }
    Some(ResearchTranscript {
        summary: "Web fetch".to_owned(),
        details: details.into_iter().map(ResearchLine::from).collect(),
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
        crate::components::ActionVariant::Default,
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
    links: Option<&str>,
    expanded: bool,
    cx: &gpui::App,
) -> gpui::Div {
    let theme = cx.hull_theme();
    let mut content = div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(crate::theme::spacing::XS));
    if expanded {
        for (index, line) in result.details.iter().enumerate() {
            let row = div()
                .w_full()
                .min_w_0()
                .text_size(px(if index == 0 || line.title {
                    crate::theme::BODY_SIZE
                } else {
                    crate::theme::META_SIZE
                }))
                .text_color(if index == 0 || line.title {
                    theme.text
                } else {
                    theme.text_muted
                });
            content = content.child(match links.zip(line.link.clone()) {
                Some((id, url)) => row.flex().child(
                    crate::components::link_action(
                        format!("research-link-{id}-{index}"),
                        line.text.clone(),
                    )
                    .max_w_full()
                    .debug_selector(move || format!("research-link-{index}"))
                    .on_click(move |_, _, cx| {
                        cx.stop_propagation();
                        crate::transcript::links::open_browser(url.clone(), cx);
                    }),
                ),
                None => row.child(line.text.clone()),
            });
        }
    }
    content
}
