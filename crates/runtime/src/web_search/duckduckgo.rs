use super::{SearchResult, normalized_attributed_result};

pub(super) fn parse_duckduckgo_results(html: &str, max_results: usize) -> Vec<SearchResult> {
    class_element_fragments(html, "div", "result")
        .into_iter()
        .filter_map(|(_, block)| {
            let (href, title) = class_elements(block, "a", "result__a", "href")
                .into_iter()
                .next()?;
            let (_, snippet) = class_elements(block, "", "result__snippet", "")
                .into_iter()
                .next()?;
            if snippet.trim().is_empty() {
                return None;
            }
            let url = decode_duckduckgo_url(&href)?;
            normalized_attributed_result(&title, &url, &snippet, "duckduckgo")
        })
        .take(max_results)
        .collect()
}

fn class_elements(
    html: &str,
    required_tag: &str,
    class: &str,
    attribute: &str,
) -> Vec<(String, String)> {
    class_element_fragments(html, required_tag, class)
        .into_iter()
        .map(|(tag, content)| {
            let value = if attribute.is_empty() {
                String::new()
            } else {
                html_attribute(tag, attribute).unwrap_or_default()
            };
            (value, decode_html_text(&strip_html_tags(content)))
        })
        .collect()
}

fn class_element_fragments<'a>(
    html: &'a str,
    required_tag: &str,
    class: &str,
) -> Vec<(&'a str, &'a str)> {
    let lowered = html.to_ascii_lowercase();
    let mut fragments = Vec::new();
    let mut cursor = 0;
    while cursor < html.len() {
        let Some(offset) = lowered[cursor..].find(class) else {
            break;
        };
        let class_position = cursor + offset;
        let Some(start) = html[..class_position].rfind('<') else {
            cursor = class_position + class.len();
            continue;
        };
        let Some(end_offset) = lowered[class_position..].find('>') else {
            break;
        };
        let end = class_position + end_offset;
        let tag = &html[start..=end];
        let Some(tag_name) = tag.strip_prefix('<').and_then(|tag| {
            tag.split(|character: char| character.is_whitespace() || character == '>')
                .next()
        }) else {
            cursor = end + 1;
            continue;
        };
        let tag_name = tag_name.trim_start_matches('/');
        if (!required_tag.is_empty() && !tag_name.eq_ignore_ascii_case(required_tag))
            || !html_attribute(tag, "class")
                .is_some_and(|classes| classes.split_ascii_whitespace().any(|value| value == class))
        {
            cursor = class_position + class.len();
            continue;
        }

        let opening = format!("<{tag_name}");
        let closing = format!("</{tag_name}");
        let content_start = end + 1;
        let mut depth = 1_usize;
        let mut scan = content_start;
        let mut content_end = None;
        let mut element_end = None;
        while let Some(offset) = lowered[scan..].find('<') {
            let token_start = scan + offset;
            let Some(token_length) = lowered[token_start..].find('>') else {
                break;
            };
            let token_end = token_start + token_length;
            let token = &lowered[token_start..=token_end];
            let remainder = &lowered[token_start..];
            let closing_matches = remainder.starts_with(&closing)
                && remainder
                    .as_bytes()
                    .get(closing.len())
                    .is_some_and(|byte| byte.is_ascii_whitespace() || *byte == b'>');
            let opening_matches = remainder.starts_with(&opening)
                && remainder
                    .as_bytes()
                    .get(opening.len())
                    .is_some_and(|byte| byte.is_ascii_whitespace() || *byte == b'>');
            if closing_matches {
                depth -= 1;
                if depth == 0 {
                    content_end = Some(token_start);
                    element_end = Some(token_end + 1);
                    break;
                }
            } else if opening_matches && !token.trim_end().ends_with("/>") {
                depth += 1;
            }
            scan = token_end + 1;
        }
        let (Some(content_end), Some(element_end)) = (content_end, element_end) else {
            break;
        };
        fragments.push((tag, &html[content_start..content_end]));
        cursor = element_end;
    }
    fragments
}

fn html_attribute(tag: &str, name: &str) -> Option<String> {
    let lowered = tag.to_ascii_lowercase();
    let marker = format!("{name}=");
    let start = lowered.find(&marker)? + marker.len();
    let value = tag.get(start..)?.trim_start();
    let quote = value.chars().next()?;
    if quote == '\'' || quote == '"' {
        let remainder = &value[quote.len_utf8()..];
        let end = remainder.find(quote)?;
        Some(remainder[..end].to_owned())
    } else {
        Some(
            value
                .split(|character: char| character.is_whitespace() || character == '>')
                .next()?
                .to_owned(),
        )
    }
}

fn strip_html_tags(value: &str) -> String {
    let mut output = String::with_capacity(value.len());
    let mut in_tag = false;
    for character in value.chars() {
        match character {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => output.push(character),
            _ => {}
        }
    }
    output.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn decode_html_text(value: &str) -> String {
    let mut output = String::with_capacity(value.len());
    let mut remainder = value;
    while let Some(start) = remainder.find('&') {
        output.push_str(&remainder[..start]);
        let after_ampersand = &remainder[start + 1..];
        let Some(end) = after_ampersand.find(';').filter(|end| *end <= 12) else {
            output.push('&');
            remainder = after_ampersand;
            continue;
        };
        let entity = &after_ampersand[..end];
        let decoded = match entity {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" | "#39" | "#x27" => Some('\''),
            "nbsp" => Some(' '),
            numeric if numeric.starts_with("#x") || numeric.starts_with("#X") => {
                u32::from_str_radix(&numeric[2..], 16)
                    .ok()
                    .and_then(char::from_u32)
            }
            numeric if numeric.starts_with('#') => {
                numeric[1..].parse::<u32>().ok().and_then(char::from_u32)
            }
            _ => None,
        };
        if let Some(decoded) = decoded {
            output.push(decoded);
        } else {
            output.push('&');
            output.push_str(entity);
            output.push(';');
        }
        remainder = &after_ampersand[end + 1..];
    }
    output.push_str(remainder);
    output.trim().to_owned()
}

fn decode_duckduckgo_url(value: &str) -> Option<String> {
    let value = decode_html_text(value);
    let candidate = if value.starts_with("//") {
        format!("https:{value}")
    } else if value.starts_with('/') {
        format!("https://duckduckgo.com{value}")
    } else {
        value
    };
    let parsed = url::Url::parse(&candidate).ok()?;
    if parsed
        .host_str()
        .is_some_and(|host| host == "duckduckgo.com" || host.ends_with(".duckduckgo.com"))
        && let Some(target) = parsed
            .query_pairs()
            .find_map(|(key, value)| (key == "uddg").then(|| value.into_owned()))
    {
        return Some(target);
    }
    Some(candidate)
}

pub(super) fn is_duckduckgo_challenge(html: &str) -> bool {
    let lowered = html.to_ascii_lowercase();
    [
        "anomaly-modal",
        "anomaly.js",
        "captcha",
        "g-recaptcha",
        "unusual traffic",
    ]
    .iter()
    .any(|marker| lowered.contains(marker))
}
