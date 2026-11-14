//! Newest-first path globbing with a caller-selected result window.
use super::{compile_relative_glob, relative_display, resolve_base, walk_budgeted};
use crate::filesystem_scan::{LinkPolicy, scan_budget_description};
use std::{fs, path::Path};

#[cfg(test)]
pub(super) fn glob_sync(
    root: &Path,
    path: Option<&str>,
    pattern: &str,
    limit: usize,
    cancellation: tokio_util::sync::CancellationToken,
) -> Result<String, ()> {
    glob_sync_with_links(root, path, pattern, limit, LinkPolicy::Follow, cancellation)
}

#[expect(
    clippy::too_many_arguments,
    clippy::too_many_lines,
    reason = "The bounded glob walk needs its query, result bound, traversal policy and cancellation."
)]
pub(super) fn glob_sync_with_links(
    root: &Path,
    path: Option<&str>,
    pattern: &str,
    limit: usize,
    link_policy: LinkPolicy,
    cancellation: tokio_util::sync::CancellationToken,
) -> Result<String, ()> {
    let (canonical_root, base) = resolve_base(root, path)?;
    let matcher = compile_relative_glob(pattern)?;
    let mut matched_files = Vec::new();
    let (incomplete, budget_reached) = walk_budgeted(
        &base,
        cancellation,
        link_policy.follows_links(),
        |entry, incomplete| {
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
            let relative = relative_display(&canonical_root, &base, entry.path());
            if !matcher.is_match(&relative) {
                return;
            }
            let modified = metadata.modified().ok();
            *incomplete |= modified.is_none();
            matched_files.push((modified, relative));
        },
    )?;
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
