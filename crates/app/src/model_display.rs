/// A readable label only; the original identifier remains the route target.
pub(crate) fn name(id: &str) -> String {
    let mut parts = Vec::new();
    for part in id.split(['-', '_', '/']) {
        if part.is_empty() {
            continue;
        }
        let previous_number = parts
            .last()
            .is_some_and(|s: &String| s.chars().all(|c| c.is_ascii_digit() || c == '.'));
        if part.len() == 1 && part.chars().all(|c| c.is_ascii_digit()) && previous_number {
            if let Some(last) = parts.last_mut() {
                last.push('.');
                last.push_str(part);
            }
        } else if part.eq_ignore_ascii_case("gpt") {
            parts.push("GPT".to_owned());
        } else {
            let mut chars = part.chars();
            if let Some(first) = chars.next() {
                parts.push(first.to_uppercase().chain(chars).collect());
            }
        }
    }
    let label = parts.join(" ");
    label
        .strip_prefix("GPT ")
        .map_or(label.clone(), |rest| format!("GPT-{rest}"))
}

pub(crate) fn label(id: &str, display_name: Option<&str>) -> String {
    let label = display_name
        .filter(|name| !name.trim().is_empty())
        .map_or_else(|| name(id), str::to_owned);
    crate::transcript::without_control_and_bidi(&label)
}

#[cfg(test)]
mod tests;
