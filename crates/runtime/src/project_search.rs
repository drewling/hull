mod glob_newest;
#[cfg(test)]
use glob_newest::glob_sync;
use glob_newest::glob_sync_with_links;

use crate::{
    filesystem_scan::{LinkPolicy, ScanBudget, ScanStep, scan_budget_description},
    tools::tool_error,
};
use globset::{GlobBuilder, GlobMatcher};
use grep_regex::RegexMatcherBuilder;
use grep_searcher::{BinaryDetection, SearcherBuilder, sinks};
use hull_core::{ContentBlock, RunContext, ToolCall, ToolOutcome};
use ignore::{DirEntry, WalkBuilder};
use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
};
use tokio_util::sync::CancellationToken;

const DEFAULT_RESULTS: usize = 250;
const MAX_LINE_CHARS: usize = 500;
const MAX_DISCLOSED_OVERSIZED_PATHS: usize = 5;

#[expect(
    clippy::too_many_lines,
    reason = "Grep argument parsing and the cancellation-aware scan dispatch stay together."
)]
pub(super) async fn grep(
    root: PathBuf,
    context: &RunContext,
    call: &ToolCall,
    cancellation: CancellationToken,
    limit_file_tools_to_project: bool,
) -> ToolOutcome {
    if context.project().is_none() {
        return denied();
    }
    if cancellation.is_cancelled() {
        return ToolOutcome::Error {
            code: "outcome_unknown".into(),
            message: "project search was admitted but did not start".into(),
        };
    }
    let args = call.arguments();
    let pattern = args
        .get("pattern")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let path_arg = args
        .get("path")
        .and_then(serde_json::Value::as_str)
        .map(str::to_owned);
    let glob_pattern = args
        .get("glob")
        .and_then(serde_json::Value::as_str)
        .map(str::to_owned);
    let case_insensitive = args
        .get("case_insensitive")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false);
    let context_lines = args
        .get("context")
        .and_then(serde_json::Value::as_u64)
        .unwrap_or(0)
        .min(10) as usize;
    let mode = args
        .get("output_mode")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("files_with_matches")
        .to_owned();
    let limit = bounded_limit(args.get("head_limit"), DEFAULT_RESULTS);
    let link_policy = LinkPolicy::for_project_limit(limit_file_tools_to_project);
    run_scan(
        cancellation,
        move |scan_cancellation| {
            grep_sync_with_links(
                &root,
                path_arg.as_deref(),
                &pattern,
                glob_pattern.as_deref(),
                case_insensitive,
                context_lines,
                &mode,
                limit,
                link_policy,
                scan_cancellation,
            )
        },
        "search_failed",
        "project search could not be completed",
    )
    .await
}

pub(super) async fn glob(
    root: PathBuf,
    context: &RunContext,
    call: &ToolCall,
    cancellation: CancellationToken,
    limit_file_tools_to_project: bool,
) -> ToolOutcome {
    if context.project().is_none() {
        return denied();
    }
    if cancellation.is_cancelled() {
        return ToolOutcome::Error {
            code: "outcome_unknown".into(),
            message: "project search was admitted but did not start".into(),
        };
    }
    let args = call.arguments();
    let pattern = args
        .get("pattern")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let path_arg = args
        .get("path")
        .and_then(serde_json::Value::as_str)
        .map(str::to_owned);
    let limit = bounded_limit(args.get("head_limit"), DEFAULT_RESULTS);
    let link_policy = LinkPolicy::for_project_limit(limit_file_tools_to_project);
    run_scan(
        cancellation,
        move |scan_cancellation| {
            glob_sync_with_links(
                &root,
                path_arg.as_deref(),
                &pattern,
                limit,
                link_policy,
                scan_cancellation,
            )
        },
        "glob_failed",
        "project glob could not be completed",
    )
    .await
}

async fn run_scan<F>(
    cancellation: CancellationToken,
    scan: F,
    failure_code: &'static str,
    failure_message: &'static str,
) -> ToolOutcome
where
    F: FnOnce(CancellationToken) -> Result<String, ()> + Send + 'static,
{
    let scan_cancellation = cancellation.clone();
    match tokio::task::spawn_blocking(move || scan(scan_cancellation)).await {
        Ok(Ok(text)) => success(text),
        Ok(Err(())) if cancellation.is_cancelled() => ToolOutcome::Cancelled,
        _ => tool_error(failure_code, failure_message),
    }
}

#[cfg(test)]
#[expect(
    clippy::too_many_arguments,
    reason = "Existing unit tests use the unrestricted scan policy."
)]
fn grep_sync(
    root: &Path,
    path: Option<&str>,
    pattern: &str,
    glob_pattern: Option<&str>,
    case_insensitive: bool,
    context_lines: usize,
    mode: &str,
    limit: usize,
    cancellation: CancellationToken,
) -> Result<String, ()> {
    grep_sync_with_links(
        root,
        path,
        pattern,
        glob_pattern,
        case_insensitive,
        context_lines,
        mode,
        limit,
        LinkPolicy::Follow,
        cancellation,
    )
}

#[expect(
    clippy::too_many_lines,
    clippy::too_many_arguments,
    reason = "The walk, filtering, and bounded result rendering share one iterator state and error boundary."
)]
fn grep_sync_with_links(
    root: &Path,
    path: Option<&str>,
    pattern: &str,
    glob_pattern: Option<&str>,
    case_insensitive: bool,
    context_lines: usize,
    mode: &str,
    limit: usize,
    link_policy: LinkPolicy,
    cancellation: CancellationToken,
) -> Result<String, ()> {
    let (canonical_root, base) = resolve_base(root, path)?;
    let matcher = RegexMatcherBuilder::new()
        .case_insensitive(case_insensitive)
        .build(pattern)
        .map_err(|_| ())?;
    let glob_matcher = glob_pattern.map(compile_relative_glob).transpose()?;
    let mut searcher = SearcherBuilder::new()
        .line_number(true)
        .binary_detection(BinaryDetection::quit(b'\0'))
        .build();
    let mut output = Vec::new();
    let mut omitted = 0usize;
    let mut oversized_file_count = 0usize;
    let mut oversized_paths = Vec::new();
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
            if glob_matcher.as_ref().is_some_and(|matcher| {
                !matcher.is_match(relative_display(&canonical_root, &base, entry.path()))
            }) {
                return;
            }
            if metadata.len() > crate::MAX_PROJECT_FILE_BYTES as u64 {
                oversized_file_count += 1;
                if oversized_paths.len() < MAX_DISCLOSED_OVERSIZED_PATHS {
                    oversized_paths.push(relative_display(&canonical_root, &base, entry.path()));
                }
                return;
            }
            let mut line_numbers = BTreeSet::new();
            let mut sink = sinks::UTF8(|line_number, _line: &str| {
                if let Ok(line_number) = usize::try_from(line_number) {
                    line_numbers.insert(line_number);
                }
                Ok(true)
            });
            if searcher
                .search_path(&matcher, entry.path(), &mut sink)
                .is_err()
            {
                *incomplete = true;
                return;
            }
            if line_numbers.is_empty() {
                return;
            }
            let shown_path = relative_display(&canonical_root, &base, entry.path());
            match mode {
                "count" => push_bounded(
                    &mut output,
                    format!("{shown_path}:{}", line_numbers.len()),
                    limit,
                    &mut omitted,
                ),
                "content" => {
                    let Ok(text) = fs::read_to_string(entry.path()) else {
                        *incomplete = true;
                        return;
                    };
                    let lines: Vec<_> = text.lines().collect();
                    let mut selected = BTreeSet::new();
                    for line in &line_numbers {
                        let start = line.saturating_sub(context_lines).max(1);
                        let end = line.saturating_add(context_lines).min(lines.len());
                        selected.extend(start..=end);
                    }
                    for number in selected {
                        let Some(line) = lines.get(number.saturating_sub(1)) else {
                            continue;
                        };
                        let marker = if line_numbers.contains(&number) {
                            ':'
                        } else {
                            '-'
                        };
                        let content = truncate_line(line);
                        push_bounded(
                            &mut output,
                            format!("{shown_path}{marker}{number}{marker}{content}"),
                            limit,
                            &mut omitted,
                        );
                    }
                }
                _ => push_bounded(&mut output, shown_path, limit, &mut omitted),
            }
        },
    )?;
    if omitted > 0 {
        if incomplete || oversized_file_count > 0 || budget_reached {
            output.push(format!("[At least {omitted} scanned results omitted]"));
        } else {
            output.push(format!("[{omitted} results omitted]"));
        }
    }
    if oversized_file_count > 0 {
        let disclosed_paths = oversized_paths
            .iter()
            .map(|path| format!("{:?}", truncate_line(path)))
            .collect::<Vec<_>>()
            .join(", ");
        let undisclosed_count = oversized_file_count.saturating_sub(oversized_paths.len());
        let undisclosed = if undisclosed_count > 0 {
            format!(" and {undisclosed_count} more")
        } else {
            String::new()
        };
        output.push(format!(
            "[Search incomplete: skipped {oversized_file_count} file(s) larger than 1 MiB; matches may be missing. Skipped paths: {disclosed_paths}{undisclosed}]"
        ));
    }
    if budget_reached {
        output.push(format!(
            "[Search incomplete: {}; matches may be missing. Narrow the path or pattern and retry.]",
            scan_budget_description()
        ));
    }
    if incomplete {
        output.push(
            "[Search incomplete: one or more files or directories could not be read; matches may be missing.]"
                .into(),
        );
    }
    Ok(if output.is_empty() {
        "No matches.".into()
    } else {
        output.join("\n")
    })
}

fn walker(base: &Path, follow_links: bool) -> WalkBuilder {
    let mut builder = WalkBuilder::new(base);
    builder
        .hidden(false)
        .follow_links(follow_links)
        .require_git(false)
        .add_custom_ignore_filename(".agentignore");
    builder
}

fn walk_budgeted(
    base: &Path,
    cancellation: CancellationToken,
    follow_links: bool,
    mut visit: impl FnMut(DirEntry, &mut bool),
) -> Result<(bool, bool), ()> {
    let mut incomplete = false;
    let mut budget_reached = false;
    let mut budget = ScanBudget::new(cancellation);
    for entry in walker(base, follow_links).build() {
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
        if !follow_links {
            match fs::symlink_metadata(entry.path()) {
                Ok(metadata) if metadata.file_type().is_symlink() => {
                    incomplete = true;
                    continue;
                }
                Ok(_) => {}
                Err(_) => {
                    incomplete = true;
                    continue;
                }
            }
        }
        visit(entry, &mut incomplete);
    }
    Ok((incomplete, budget_reached))
}

fn compile_relative_glob(pattern: &str) -> Result<GlobMatcher, ()> {
    if pattern.is_empty()
        || pattern.starts_with('/')
        || pattern.starts_with('\\')
        || Path::new(pattern).is_absolute()
        || pattern
            .replace('\\', "/")
            .split('/')
            .any(|component| component == "..")
    {
        return Err(());
    }
    let normalized = pattern.replace('\\', "/");
    let recursive = if normalized.contains('/') {
        normalized
    } else {
        format!("**/{normalized}")
    };
    let mut builder = GlobBuilder::new(&recursive);
    builder.literal_separator(true);
    builder
        .build()
        .map(|glob| glob.compile_matcher())
        .map_err(|_| ())
}

fn bounded_limit(value: Option<&serde_json::Value>, default: usize) -> usize {
    value
        .and_then(serde_json::Value::as_u64)
        .and_then(|number| usize::try_from(number).ok())
        .unwrap_or(default)
}

fn resolve_base(root: &Path, path: Option<&str>) -> Result<(PathBuf, PathBuf), ()> {
    hull_store::validate_project_root(root).map_err(|_| ())?;
    let canonical_root = fs::canonicalize(root).map_err(|_| ())?;
    let candidate = path
        .filter(|path| !path.is_empty() && *path != ".")
        .map_or_else(|| canonical_root.clone(), |path| canonical_root.join(path));
    let resolved = fs::canonicalize(candidate).map_err(|_| ())?;
    if !resolved.is_dir() && !resolved.is_file() {
        return Err(());
    }
    Ok((canonical_root, resolved))
}

fn relative_display(root: &Path, base: &Path, path: &Path) -> String {
    let relative = path
        .strip_prefix(root)
        .or_else(|_| path.strip_prefix(base))
        .unwrap_or(path);
    let relative = if relative.as_os_str().is_empty() {
        path.file_name().map(Path::new).unwrap_or(path)
    } else {
        relative
    };
    relative.to_string_lossy().replace('\\', "/")
}

fn truncate_line(line: &str) -> String {
    let mut chars = line.chars();
    let short: String = chars.by_ref().take(MAX_LINE_CHARS).collect();
    if chars.next().is_some() {
        format!("{short}…")
    } else {
        short
    }
}

fn push_bounded(output: &mut Vec<String>, value: String, limit: usize, omitted: &mut usize) {
    if output.len() < limit {
        output.push(value);
    } else {
        *omitted += 1;
    }
}

fn success(text: String) -> ToolOutcome {
    ToolOutcome::Success {
        content: vec![ContentBlock::Text { text }],
    }
}
fn denied() -> ToolOutcome {
    ToolOutcome::Denied {
        reason: "project search is outside the authorized project".into(),
    }
}
#[cfg(test)]
mod tests;
