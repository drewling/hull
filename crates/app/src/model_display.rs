use std::collections::HashMap;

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

/// Keep the highest numeric version for each inferred family, retaining unversioned identifiers.
pub(crate) fn latest<'a>(ids: impl IntoIterator<Item = &'a str>) -> Vec<&'a str> {
    let ids: Vec<_> = ids.into_iter().collect();
    let mut highest: HashMap<String, (Vec<u32>, u32)> = HashMap::new();
    for id in &ids {
        if let Some((family, version)) = family_version(id) {
            let current = highest.entry(family).or_default();
            if version > *current {
                *current = version;
            }
        }
    }
    ids.into_iter()
        .filter(|id| {
            family_version(id)
                .is_none_or(|(family, version)| highest.get(&family) == Some(&version))
        })
        .collect()
}

fn family_version(id: &str) -> Option<(String, (Vec<u32>, u32))> {
    // Claude snapshot dates break ties within a release, not between releases.
    let (id, snapshot) = id
        .rsplit_once('-')
        .filter(|(base, suffix)| {
            base.starts_with("claude-") && suffix.len() == 8 && suffix.starts_with("20")
        })
        .and_then(|(base, suffix)| Some((base, suffix.parse::<u32>().ok()?)))
        .unwrap_or((id, 0));
    let mut family = Vec::new();
    let mut version = Vec::new();
    for part in id.split(['-', '_', '/', '.']) {
        if part.is_empty() {
            continue;
        }
        if part.chars().all(|c| c.is_ascii_digit()) {
            if let Ok(number) = part.parse() {
                version.push(number);
            }
        } else {
            family.push(part.to_ascii_lowercase());
        }
    }
    (!version.is_empty() && !family.is_empty()).then(|| (family.join("/"), (version, snapshot)))
}

#[cfg(test)]
mod tests;
