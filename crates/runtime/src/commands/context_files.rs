use super::{CommandError, MAX_CONTEXT_BYTES, read_bounded};

use std::{fs, path::Path};

pub(super) fn expand_context_files(
    body: &str,
    project_root: Option<&Path>,
) -> Result<String, CommandError> {
    let root = project_root
        .map(fs::canonicalize)
        .transpose()
        .map_err(|_| CommandError::ContextFile)?;
    let mut output = String::with_capacity(body.len());
    let mut pending = body;
    while let Some(start) = pending.find('@') {
        output.push_str(&pending[..start]);
        let after = &pending[start + 1..];
        let end = after
            .find(|character: char| {
                character.is_whitespace() || matches!(character, ')' | ']' | ',')
            })
            .unwrap_or(after.len());
        if end == 0 {
            output.push('@');
            pending = after;
            continue;
        }
        let root = root.as_deref().ok_or(CommandError::ContextFile)?;
        let mut reference_end = end;
        let canonical = loop {
            let candidate = root.join(&after[..reference_end]);
            if let Ok(canonical) = fs::canonicalize(&candidate)
                && canonical.starts_with(root)
                && canonical.is_file()
            {
                break canonical;
            }
            let Some(last) = after[..reference_end].chars().next_back() else {
                return Err(CommandError::ContextFile);
            };
            if !matches!(last, '.' | '!' | '?' | ':' | ';') {
                return Err(CommandError::ContextFile);
            }
            reference_end -= last.len_utf8();
        };
        let reference = &after[..reference_end];
        let opening = format!(
            "\n<context-file path={}>\n",
            serde_json::to_string(reference).map_err(|_| CommandError::ContextFile)?
        );
        let closing = "\n</context-file>\n";
        let remaining_body = &after[reference_end..];
        let reserved = output
            .len()
            .checked_add(opening.len())
            .and_then(|length| length.checked_add(closing.len()))
            .and_then(|length| length.checked_add(remaining_body.len()))
            .ok_or(CommandError::TooLarge)?;
        let remaining = MAX_CONTEXT_BYTES
            .checked_sub(reserved)
            .ok_or(CommandError::TooLarge)?;
        let remaining = u64::try_from(remaining).map_err(|_| CommandError::TooLarge)?;
        let contents = read_bounded(&canonical, remaining)?;
        output.push_str(&opening);
        output.push_str(&contents);
        output.push_str(closing);
        pending = remaining_body;
        if output.len().saturating_add(pending.len()) > MAX_CONTEXT_BYTES {
            return Err(CommandError::TooLarge);
        }
    }
    output.push_str(pending);
    if output.len() > MAX_CONTEXT_BYTES {
        return Err(CommandError::TooLarge);
    }
    Ok(output)
}
