//! Newest-first path globbing with a caller-selected result window.
use super::{
    ScanFailure, compile_relative_glob, is_confined_file, relative_display, resolve_base, walker,
};
use std::path::Path;
use tokio_util::sync::CancellationToken;

pub(super) fn glob_sync(
    root: &Path,
    path: Option<&str>,
    pattern: &str,
    limit: usize,
    cancellation: &CancellationToken,
) -> Result<String, ScanFailure> {
    let (canonical_root, base) = resolve_base(root, path)?;
    let matcher = compile_relative_glob(pattern)?;
    let mut matched_files = Vec::new();
    let mut incomplete = false;
    for entry in walker(&base).build() {
        if cancellation.is_cancelled() {
            return Err(ScanFailure::Cancelled);
        }
        let Ok(entry) = entry else {
            incomplete = true;
            continue;
        };
        let Some(kind) = entry.file_type() else {
            incomplete = true;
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
        incomplete |= modified.is_none();
        matched_files.push((modified, relative));
    }
    if cancellation.is_cancelled() {
        return Err(ScanFailure::Cancelled);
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
