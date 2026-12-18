use super::{CommandError, is_file_mention_start, read_project_file};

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
        if !is_file_mention_start(pending, start) {
            output.push('@');
            pending = after;
            continue;
        }
        let quoted = after.starts_with('"');
        let after = after.strip_prefix('"').unwrap_or(after);
        let end = if quoted {
            after.find('"').ok_or(CommandError::ContextFile)?
        } else {
            after
                .find(|character: char| {
                    character.is_whitespace() || matches!(character, ')' | ']' | ',')
                })
                .unwrap_or(after.len())
        };
        if end == 0 && !quoted {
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
            if quoted || !matches!(last, '.' | '!' | '?' | ':' | ';') {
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
        let contents = read_project_file(&canonical)?;
        output.push_str(&opening);
        output.push_str(&contents);
        output.push_str(closing);
        pending = &after[reference_end + usize::from(quoted)..];
    }
    output.push_str(pending);
    Ok(output)
}
