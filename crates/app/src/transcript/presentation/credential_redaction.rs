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
        "privatekey",
        "token",
        "password",
        "secret",
        "authorization",
        "cookie",
    ]
    .iter()
    .any(|marker| lower.ends_with(marker))
}

fn aws_credential_suffix<'a>(name: &str, value: &'a str) -> Option<&'a str> {
    let (credential, suffix) = value.split_once("; ")?;
    let valid = if name.eq_ignore_ascii_case("AWS_ACCESS_KEY_ID") {
        credential.len() == 20
            && ["AKIA", "ASIA", "AIDA", "AROA", "ANPA", "ANVA"]
                .iter()
                .any(|prefix| credential.starts_with(prefix))
            && credential
                .bytes()
                .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit())
    } else if name.eq_ignore_ascii_case("AWS_SECRET_ACCESS_KEY") {
        credential.len() == 40
            && credential
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'/' | b'+' | b'='))
    } else {
        false
    };
    valid.then_some(suffix)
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

fn sensitive_assignment(text: &str) -> Option<(&str, &str, char)> {
    text.char_indices().find_map(|(index, character)| {
        if !matches!(character, '=' | ':') {
            return None;
        }
        let prefix = text.get(..index)?;
        let value = text.get(index + character.len_utf8()..)?;
        prefix
            .split_whitespace()
            .last()
            .is_some_and(sensitive_name)
            .then_some((prefix, value, character))
    })
}

fn append_redacted_assignment(
    output: &mut String,
    prefix: &str,
    value: &str,
    delimiter: char,
) -> bool {
    // Earlier unassigned tokens and URLs still need the existing redactors.
    if append_unassigned_plain_text(output, prefix) {
        return true;
    }
    output.push(delimiter);
    output.push_str(REDACTED);
    value.trim().is_empty()
        || value.trim().eq_ignore_ascii_case("bearer")
        || value.trim_start().starts_with(['{', '['])
        || value.trim_start().starts_with(['"', '\'']) && !value.trim_end().ends_with(['"', '\''])
}

fn append_unassigned_plain_text(output: &mut String, text: &str) -> bool {
    let mut bearer = false;
    for word in text.split_inclusive(char::is_whitespace) {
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
    }
    bearer
}

fn private_key_pem_boundary(
    line: &str,
    boundary: &str,
    expected_label: Option<&str>,
) -> Option<(usize, usize, String)> {
    let normalized = line.to_ascii_uppercase();
    let prefix = if boundary == "BEGIN" {
        "-----BEGIN "
    } else {
        "-----END "
    };
    for (start, _) in normalized.match_indices(prefix) {
        let label_start = start + prefix.len();
        let Some(label_end) = normalized
            .get(label_start..)
            .and_then(|label| label.find("-----"))
            .map(|offset| label_start + offset)
        else {
            continue;
        };
        let Some(label) = normalized.get(label_start..label_end).map(str::trim) else {
            continue;
        };
        if label.contains("PRIVATE KEY") && expected_label.is_none_or(|expected| label == expected)
        {
            return Some((start, label_end + "-----".len(), label.to_owned()));
        }
    }
    None
}

fn redact_private_key_pem(text: &str) -> Option<String> {
    let mut output = String::with_capacity(text.len());
    let mut inside_private_key: Option<String> = None;
    let mut redacted = false;
    for line in text.split_inclusive('\n') {
        let content = line.strip_suffix('\n').unwrap_or(line);
        let mut remainder = content;
        loop {
            if let Some(expected_label) = inside_private_key.as_deref() {
                let Some((_, boundary_end, _)) =
                    private_key_pem_boundary(remainder, "END", Some(expected_label))
                else {
                    break;
                };
                remainder = remainder.get(boundary_end..)?;
                inside_private_key = None;
                continue;
            }
            let Some((boundary_start, boundary_end, label)) =
                private_key_pem_boundary(remainder, "BEGIN", None)
            else {
                output.push_str(remainder);
                break;
            };
            output.push_str(remainder.get(..boundary_start)?);
            output.push_str(REDACTED);
            redacted = true;
            remainder = remainder.get(boundary_end..)?;
            inside_private_key = Some(label);
        }
        if line.ends_with('\n') {
            output.push('\n');
        }
    }
    redacted.then_some(output)
}

fn redact_plain(text: &str) -> String {
    let private_key_redacted = redact_private_key_pem(text);
    let text = private_key_redacted.as_deref().unwrap_or(text);
    let mut output = String::with_capacity(text.len());
    for line in text.split_inclusive('\n') {
        let content = line.strip_suffix('\n').unwrap_or(line);
        let mut remainder = content;
        loop {
            let Some((prefix, value, delimiter)) = sensitive_assignment(remainder) else {
                if append_unassigned_plain_text(&mut output, remainder) {
                    return output;
                }
                break;
            };
            let name = prefix.split_whitespace().last().unwrap_or_default();
            let suffix = aws_credential_suffix(name, value);
            if append_redacted_assignment(&mut output, prefix, value, delimiter) {
                return output;
            }
            let Some(suffix) = suffix else {
                break;
            };
            output.push_str("; ");
            remainder = suffix;
        }
        if line.ends_with('\n') {
            output.push('\n');
        }
    }
    output
}
