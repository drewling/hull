//! Newest-first path globbing with a caller-selected result window.
use super::{
    SearchError, compile_relative_glob, path_relative_to, relative_display, resolve_base,
    walk_budgeted, walker,
};
use crate::filesystem_scan::scan_budget_description;
use std::{fs, path::Path};

pub(super) fn glob_sync(
    root: &Path,
    path: Option<&str>,
    pattern: &str,
    limit: usize,
    cancellation: tokio_util::sync::CancellationToken,
) -> Result<String, SearchError> {
    let (canonical_root, base) = resolve_base(root, path).map_err(|_| SearchError::Path)?;
    let matcher = compile_relative_glob(pattern).map_err(|_| SearchError::Glob)?;
    let mut matched_files = Vec::new();
    let (incomplete, budget_reached) =
        walk_budgeted(walker(&base), cancellation, |entry, incomplete| {
            let metadata = match fs::metadata(entry.path()) {
                Ok(metadata) => metadata,
                Err(_) => {
                    *incomplete = true;
                    return;
                }
            };
            if !metadata.is_file() {
                return;
            }
            if !matcher.is_match(path_relative_to(&base, entry.path())) {
                return;
            }
            let relative = relative_display(&canonical_root, &base, entry.path());
            let modified = metadata.modified().ok();
            *incomplete |= modified.is_none();
            matched_files.push((modified, relative));
        })
        .map_err(|_| SearchError::Failed)?;
    matched_files.sort_by(|left, right| right.0.cmp(&left.0).then_with(|| left.1.cmp(&right.1)));
    let omitted = matched_files.len().saturating_sub(limit);
    let mut output: Vec<_> = matched_files
        .into_iter()
        .take(limit)
        .map(|(_, path)| path)
        .collect();
    if omitted > 0 {
        if incomplete || budget_reached {
            output.push(format!(
                "[At least {omitted} scanned results omitted; narrow the pattern or path and retry]"
            ));
        } else {
            output.push(format!(
                "[{omitted} results omitted; narrow the pattern or path]"
            ));
        }
    }
    if budget_reached {
        output.push(format!(
            "[Glob incomplete: {}; matches or ordering may be incomplete. Narrow the path or pattern and retry.]",
            scan_budget_description()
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
