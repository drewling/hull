/// The one name a model has everywhere: read from its identifier, which every surface holds, and not
/// from the provider's display name, which only arrives with a model list. The identifier remains the
/// route target.
pub(crate) fn name(id: &str) -> String {
    let id = crate::format::without_control_and_bidi(id);
    // What comes before the last slash names a vendor or a folder, not the model.
    let segment = id.rsplit('/').next().unwrap_or_default();
    let mut parts = Vec::new();
    for part in segment.split(['-', '_']) {
        // A release date ("-20251001") is not part of the name.
        let date = part.len() == 8 && part.bytes().all(|byte| byte.is_ascii_digit());
        if part.is_empty() || date {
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
