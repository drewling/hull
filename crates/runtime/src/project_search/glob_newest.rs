//! Newest-first path globbing with a caller-selected result window.
use super::{compile_relative_glob, relative_display, resolve_base, walker};
use crate::filesystem_scan::{ScanBudget, ScanStep, scan_budget_description};
use std::{fs, path::Path};

pub(super) fn glob_sync(
    root: &Path,
    path: Option<&str>,
    pattern: &str,
    limit: usize,
    cancellation: tokio_util::sync::CancellationToken,
) -> Result<String, ()> {
    let (canonical_root, base) = resolve_base(root, path)?;
    let matcher = compile_relative_glob(pattern)?;
    let mut matched_files = Vec::new();
    let mut incomplete = false;
    let mut budget_reached = false;
    let mut budget = ScanBudget::new(cancellation);
    for entry in walker(&base).build() {
        match budget.visit_entry() {
            ScanStep::Continue => {}
            ScanStep::LimitReached => {
                budget_reached = true;
                break;
            }
            ScanStep::Cancelled => return Err(()),
        }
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
