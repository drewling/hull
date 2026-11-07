use std::fmt;

pub(super) const MAX_PROVIDER_HTTP_ERROR_MESSAGE_CHARS: usize = 240;
const SAFE_ANTHROPIC_ERROR_FIELDS: &[&str] = &[
    "allowed_callers",
    "cache_control",
    "citations",
    "content",
    "data",
    "description",
    "enum",
    "format",
    "id",
    "input",
    "input_schema",
    "items",
    "max_results",
    "max_tokens",
    "max_uses",
    "media_type",
    "messages",
    "metadata",
    "model",
    "name",
    "output_config",
    "properties",
    "query",
    "reason",
    "required",
    "role",
    "schema",
    "source",
    "stop_sequences",
    "stream",
    "system",
    "temperature",
    "text",
    "thinking",
    "tool_choice",
    "tools",
    "top_p",
    "type",
    "url",
    "value",
];

/// Conservative, bounded text from a provider HTTP error response.
///
/// Only sanitized messages can be constructed by provider adapters. Messages that look like they
/// contain credentials, URLs, or quoted request data are omitted rather than exposed.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct SafeProviderHttpErrorMessage(Option<String>);

impl SafeProviderHttpErrorMessage {
    pub(crate) fn from_untrusted(message: Option<&str>) -> Self {
        let Some(message) = message.map(str::trim).filter(|message| !message.is_empty()) else {
            return Self(None);
        };
        let Some((path, detail)) = message.split_once(':') else {
            return Self(None);
        };
        let Some(path) = safe_provider_error_path(path.trim()) else {
            return Self(None);
        };
        let summary = safe_provider_error_summary(detail);
        let bounded: String = format!("{path}: {summary}")
            .chars()
            .take(MAX_PROVIDER_HTTP_ERROR_MESSAGE_CHARS)
            .collect();
        Self(Some(bounded))
    }
}

fn safe_provider_error_path(path: &str) -> Option<String> {
    if path.is_empty()
        || path.len() > 120
        || !path.is_ascii()
        || !path
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.' | b'[' | b']'))
    {
        return None;
    }

    let normalized = path.replace(['[', ']'], ".");
    for segment in normalized.split('.').filter(|segment| !segment.is_empty()) {
        if segment.bytes().all(|byte| byte.is_ascii_digit()) {
            continue;
        }
        if !SAFE_ANTHROPIC_ERROR_FIELDS.contains(&segment) {
            return None;
        }
    }
    Some(path.to_owned())
}

fn safe_provider_error_summary(detail: &str) -> &'static str {
    let detail = detail.to_ascii_lowercase();
    if detail.contains("extra inputs are not permitted") {
        "extra inputs are not permitted"
    } else if detail.contains("field required") {
        "field required"
    } else if detail.contains("not supported") {
        "not supported"
    } else if detail.contains("not permitted") {
        "not permitted"
    } else if detail.contains("unknown field") || detail.contains("unknown parameter") {
        "unknown field or parameter"
    } else if detail.contains("missing") {
        "missing value"
    } else if detail.contains("expected") || detail.contains("should be") {
        "invalid value"
    } else if detail.contains("too many") || detail.contains("maximum") {
        "maximum limit exceeded"
    } else if detail.contains("too few") || detail.contains("minimum") {
        "minimum limit not met"
    } else if detail.contains("invalid") {
        "invalid value"
    } else {
        "provider validation failed"
    }
}

impl fmt::Display for SafeProviderHttpErrorMessage {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(message) = &self.0 {
            write!(formatter, ": {message}")?;
        }
        Ok(())
    }
}
