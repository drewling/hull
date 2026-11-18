use serde_json::Value;

const REDACTED: &str = "[credential redacted]";

/// Best-effort display protection, not a detector for every possible secret.
pub(super) fn redact_tool_text(text: &str) -> String {
    let cleaned = text
        .split('\n')
        .map(super::without_control_and_bidi)
        .collect::<Vec<_>>()
        .join("\n");
    let text = cleaned.as_str();
    if let Ok(mut value) = serde_json::from_str::<Value>(text)
        && redact_json(&mut value)
        && let Ok(redacted) = serde_json::to_string(&value)
    {
        return redacted;
    }
    redact_plain(text)
}

fn sensitive_name(name: &str) -> bool {
    let name = name.trim_matches(|ch: char| !ch.is_ascii_alphanumeric() && ch != '_' && ch != '-');
    if !name
        .chars()
        .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-'))
    {
        return false;
    }
    let lower = name.to_ascii_lowercase().replace(['-', '_'], "");
    [
        "apikey",
        "accesskey",
        "awsaccesskeyid",
        "token",
        "password",
        "secret",
        "authorization",
        "cookie",
    ]
    .iter()
    .any(|marker| lower.ends_with(marker))
}

fn redact_json(value: &mut Value) -> bool {
    match value {
        Value::Object(fields) => fields.iter_mut().fold(false, |changed, (key, value)| {
            if sensitive_name(key) {
                *value = Value::String(REDACTED.to_owned());
                true
            } else {
                redact_json(value) || changed
            }
        }),
        Value::Array(items) => {
            let mut changed = false;
            for value in items {
                changed |= redact_json(value);
            }
            changed
        }
        Value::String(text) => {
            let redacted = redact_plain(text);
            if redacted == *text {
                false
            } else {
                *text = redacted;
                true
            }
        }
        _ => false,
    }
}

fn redact_url(text: &str) -> Option<String> {
    let without_prefix = text.trim_start_matches(['(', '[', '<', '"', '\'']);
    let candidate = without_prefix.trim_end_matches([')', ']', '>', '"', '\'', ',', ';', '.']);
    let (mut url, candidate) = match url::Url::parse(candidate) {
        Ok(url) => (url, candidate),
        Err(_) => (url::Url::parse(without_prefix).ok()?, without_prefix),
    };
    let prefix = text.get(..text.len() - without_prefix.len())?;
    let suffix = without_prefix.get(candidate.len()..)?;
    if !matches!(url.scheme(), "http" | "https") {
        return None;
    }
    let has_userinfo = !url.username().is_empty() || url.password().is_some();
    let mut changed = has_userinfo;
    let pairs = url
        .query_pairs()
        .map(|(key, value)| {
            let value = if sensitive_name(&key) {
                changed = true;
                REDACTED.to_owned()
            } else {
                value.into_owned()
            };
            (key.into_owned(), value)
        })
        .collect::<Vec<_>>();
    if !changed {
        return None;
    }
    if has_userinfo {
        url.set_username("").ok()?;
        url.set_password(None).ok()?;
    }
    if !pairs.is_empty() {
        url.query_pairs_mut().clear().extend_pairs(pairs);
    }
    Some(format!("{prefix}{url}{suffix}"))
}

fn redact_plain(text: &str) -> String {
    let mut output = String::with_capacity(text.len());
    for line in text.split_inclusive('\n') {
        let content = line.strip_suffix('\n').unwrap_or(line);
        if let Some((prefix, value)) = content.char_indices().find_map(|(index, character)| {
            if !matches!(character, '=' | ':') {
                return None;
            }
            let prefix = content.get(..index)?;
            let value = content.get(index + character.len_utf8()..)?;
            prefix
                .split_whitespace()
                .last()
                .is_some_and(sensitive_name)
                .then_some((prefix, value))
        }) {
            output.push_str(prefix);
            output.push_str(if content.as_bytes().get(prefix.len()) == Some(&b'=') {
                "="
            } else {
                ":"
            });
            output.push_str(REDACTED);
            if value.trim().is_empty()
                || value.trim().eq_ignore_ascii_case("bearer")
                || value.trim_start().starts_with(['{', '['])
                || value.trim_start().starts_with(['"', '\''])
                    && !value.trim_end().ends_with(['"', '\''])
            {
                return output;
            }
        } else {
            let mut bearer = false;
            for word in content.split_inclusive(char::is_whitespace) {
                let trimmed = word.trim_end_matches(char::is_whitespace);
                let spacing = &word[trimmed.len()..];
                let token = trimmed.trim_start_matches(['(', '[', '`', '"', '\'']);
                if bearer || token.starts_with("sk-") {
                    output.push_str(REDACTED);
                } else if let Some(redacted) = redact_url(trimmed) {
                    output.push_str(&redacted);
                } else {
                    output.push_str(trimmed);
                }
                bearer = token.eq_ignore_ascii_case("bearer");
                output.push_str(spacing);
            }
            if bearer {
                output.push_str(REDACTED);
                return output;
            }
        }
        if line.ends_with('\n') {
            output.push('\n');
        }
    }
    output
}
