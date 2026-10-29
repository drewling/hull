//! Compatibility path: unpaged requests retain newest-first ordering.
use super::{
    MAX_VISITED_ENTRIES, compile_relative_glob, is_confined_file, relative_display, resolve_base,
    walker,
};
use std::path::Path;

pub(super) fn glob_sync(
    root: &Path,
    path: Option<&str>,
    pattern: &str,
    limit: usize,
) -> Result<String, ()> {
    let (canonical_root, base) = resolve_base(root, path)?;
    let matcher = compile_relative_glob(pattern)?;
    let mut matched_files = Vec::new();
    let mut visited = 0usize;
    let mut truncated_walk = false;
    for entry in walker(&base).build() {
        let Ok(entry) = entry else { continue };
        visited += 1;
        if visited > MAX_VISITED_ENTRIES {
            truncated_walk = true;
            break;
        }
        let Some(kind) = entry.file_type() else {
            continue;
        };
        if !kind.is_file() || kind.is_symlink() || !is_confined_file(&canonical_root, entry.path())
        {
            continue;
        }
        let relative = relative_display(&canonical_root, entry.path());
        if !matcher.is_match(&relative) {
            continue;
        }
        let modified = entry
            .metadata()
            .ok()
            .and_then(|metadata| metadata.modified().ok());
        matched_files.push((modified, relative));
    }
    matched_files.sort_by(|left, right| right.0.cmp(&left.0).then_with(|| left.1.cmp(&right.1)));
    let omitted = matched_files.len().saturating_sub(limit);
    let mut output: Vec<_> = matched_files
        .into_iter()
        .take(limit)
        .map(|(_, path)| path)
        .collect();
    if truncated_walk {
        output.push(format!("[Search incomplete: {omitted} known results omitted; scan limit reached, additional unseen results unknown. Use order=path for continuation.]"));
    } else if omitted > 0 {
        output.push(format!(
            "[{omitted} results omitted; use order=path for continuation]"
        ));
    }
    Ok(if output.is_empty() {
        "No files matched.".into()
    } else {
        output.join("\n")
    })
}
