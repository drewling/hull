//! Newest-first path globbing with a caller-selected result window.
use super::{compile_relative_glob, relative_display, resolve_base, walker};
use std::{fs, path::Path};

pub(super) fn glob_sync(
    root: &Path,
    path: Option<&str>,
    pattern: &str,
    limit: usize,
) -> Result<String, ()> {
    let (canonical_root, base) = resolve_base(root, path)?;
    let matcher = compile_relative_glob(pattern)?;
    let mut matched_files = Vec::new();
    let mut incomplete = false;
    for entry in walker(&base).build() {
        let Ok(entry) = entry else {
            incomplete = true;
            continue;
        };
        let metadata = match fs::metadata(entry.path()) {
            Ok(metadata) => metadata,
            Err(_) => {
                incomplete = true;
                continue;
            }
        };
        if !metadata.is_file() {
            continue;
        }
        let relative = relative_display(&canonical_root, &base, entry.path());
        if !matcher.is_match(&relative) {
            continue;
        }
        let modified = metadata.modified().ok();
        incomplete |= modified.is_none();
        matched_files.push((modified, relative));
    }
    matched_files.sort_by(|left, right| right.0.cmp(&left.0).then_with(|| left.1.cmp(&right.1)));
    let omitted = matched_files.len().saturating_sub(limit);
    let mut output: Vec<_> = matched_files
        .into_iter()
        .take(limit)
        .map(|(_, path)| path)
        .collect();
    if omitted > 0 {
        output.push(format!(
            "[{omitted} results omitted; narrow the pattern or path]"
        ));
    }
    if incomplete {
        output.push(
            "[Glob incomplete: one or more paths or modification times could not be read; matches or ordering may be incomplete.]"
                .into(),
        );
    }
    Ok(if output.is_empty() {
        "No files matched.".into()
    } else {
        output.join("\n")
    })
}
