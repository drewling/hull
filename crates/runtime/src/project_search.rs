mod glob_newest;
use glob_newest::glob_sync;

use crate::{
    filesystem_scan::{ScanBudget, ScanStep, scan_budget_description},
    tools::tool_error,
};
use globset::{GlobBuilder, GlobMatcher};
use grep_matcher::Matcher;
use grep_regex::RegexMatcherBuilder;
use grep_searcher::{
    BinaryDetection, Searcher, SearcherBuilder, Sink, SinkContext, SinkMatch, sinks,
};
use hull_core::{ProjectId, ToolCall, ToolOutcome};
use ignore::{DirEntry, WalkBuilder};
use std::{
    fs,
    path::{Path, PathBuf},
};
use tokio_util::sync::CancellationToken;

const DEFAULT_RESULTS: usize = 250;
const MAX_LINE_CHARS: usize = 500;
const MAX_DISCLOSED_OVERSIZED_PATHS: usize = 5;

#[derive(Clone, Copy)]
pub(super) enum SearchError {
    Pattern,
    Glob,
    Path,
    Failed,
}

impl SearchError {
    fn outcome(self, failure_code: &'static str, failure_message: &'static str) -> ToolOutcome {
        match self {
            Self::Pattern => tool_error(
                "invalid_pattern",
                "Invalid `pattern`: use a valid regular expression.",
            ),
            Self::Glob => tool_error(
                "invalid_glob",
                "Invalid `glob`: use a relative glob without `..` or an absolute path.",
            ),
            Self::Path => tool_error(
                "invalid_path",
                "Invalid `path`: use an existing file or directory.",
            ),
            Self::Failed => tool_error(failure_code, failure_message),
        }
    }
}

#[derive(Clone, Copy)]
enum SearchAuthorization {
    CurrentRunProject(Option<ProjectId>),
    ValidatedTarget,
}

/// Project identity, the Runtime-bound root, and how dispatch authorized this search.
pub(super) struct ProjectSearchContext {
    project: ProjectId,
    /// The folder relative paths resolve against.
    root: PathBuf,
    authorization: SearchAuthorization,
}

impl ProjectSearchContext {
    /// Call only after Store validates the explicit target, when one was supplied.
    pub(super) fn from_dispatch(
        project: ProjectId,
        root: PathBuf,
        run_project: Option<ProjectId>,
        validated_target: Option<ProjectId>,
    ) -> Self {
        let authorization = match validated_target {
            Some(target) if target == project => SearchAuthorization::ValidatedTarget,
            Some(_) => SearchAuthorization::CurrentRunProject(None),
            None => SearchAuthorization::CurrentRunProject(run_project),
        };
        Self {
            project,
            root,
            authorization,
        }
    }

    fn is_authorized(&self) -> bool {
        match self.authorization {
            SearchAuthorization::CurrentRunProject(run_project) => {
                run_project == Some(self.project)
            }
            SearchAuthorization::ValidatedTarget => true,
        }
    }
}

pub(super) async fn grep(
    context: ProjectSearchContext,
    call: &ToolCall,
    cancellation: CancellationToken,
) -> ToolOutcome {
    if !context.is_authorized() {
        return denied();
    }
    let root = context.root.clone();
    if cancellation.is_cancelled() {
        return ToolOutcome::Cancelled;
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
    run_scan(
        cancellation,
        move |scan_cancellation| {
            grep_sync(
                &root,
                path_arg.as_deref(),
                &pattern,
                glob_pattern.as_deref(),
                case_insensitive,
                context_lines,
                &mode,
                limit,
                scan_cancellation,
            )
        },
        "search_failed",
        "project search could not be completed",
    )
    .await
}

pub(super) async fn glob(
    context: ProjectSearchContext,
    call: &ToolCall,
    cancellation: CancellationToken,
) -> ToolOutcome {
    if !context.is_authorized() {
        return denied();
    }
    let root = context.root.clone();
    if cancellation.is_cancelled() {
        return ToolOutcome::Cancelled;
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
    run_scan(
        cancellation,
        move |scan_cancellation| {
            glob_sync(
                &root,
                path_arg.as_deref(),
                &pattern,
                limit,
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
    F: FnOnce(CancellationToken) -> Result<String, SearchError> + Send + 'static,
{
    let scan_cancellation = cancellation.clone();
    match tokio::task::spawn_blocking(move || scan(scan_cancellation)).await {
        Ok(Ok(text)) => success(text),
        Ok(Err(_)) if cancellation.is_cancelled() => ToolOutcome::Cancelled,
        Ok(Err(error)) => error.outcome(failure_code, failure_message),
        Err(_) => tool_error(failure_code, failure_message),
    }
}

#[expect(
    clippy::too_many_lines,
    clippy::too_many_arguments,
    reason = "The walk, filtering, and bounded result rendering share one iterator state and error boundary."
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
) -> Result<String, SearchError> {
    let (canonical_root, base) = resolve_base(root, path).map_err(|_| SearchError::Path)?;
    let matcher = RegexMatcherBuilder::new()
        .case_insensitive(case_insensitive)
        .build(pattern)
        .map_err(|_| SearchError::Pattern)?;
    let glob_matcher = glob_pattern
        .map(compile_relative_glob)
        .transpose()
        .map_err(|_| SearchError::Glob)?;
    let mut searcher_builder = SearcherBuilder::new();
    searcher_builder
        .line_number(true)
        .binary_detection(BinaryDetection::quit(b'\0'));
    if mode == "content" {
        searcher_builder
            .before_context(context_lines)
            .after_context(context_lines);
    }
    let mut searcher = searcher_builder.build();
    let mut output = Vec::new();
    let mut omitted = 0usize;
    let mut oversized_file_count = 0usize;
    let mut oversized_paths = Vec::new();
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
            if glob_matcher
                .as_ref()
                .is_some_and(|matcher| !matcher.is_match(path_relative_to(&base, entry.path())))
            {
                return;
            }
            if metadata.len() > crate::MAX_PROJECT_FILE_BYTES as u64 {
                oversized_file_count += 1;
                if oversized_paths.len() < MAX_DISCLOSED_OVERSIZED_PATHS {
                    oversized_paths.push(relative_display(&canonical_root, &base, entry.path()));
                }
                return;
            }
            let shown_path = relative_display(&canonical_root, &base, entry.path());
            match mode {
                "content" => {
                    let mut sink = ContentSink {
                        path: &shown_path,
                        matcher: &matcher,
                        output: &mut output,
                        limit,
                        omitted: &mut omitted,
                    };
                    if searcher
                        .search_path(&matcher, entry.path(), &mut sink)
                        .is_err()
                    {
                        *incomplete = true;
                    }
                }
                _ => {
                    let mut count = 0usize;
                    let mut sink = sinks::UTF8(|_line_number, _line: &str| {
                        count += 1;
                        Ok(mode == "count")
                    });
                    if searcher
                        .search_path(&matcher, entry.path(), &mut sink)
                        .is_err()
                    {
                        *incomplete = true;
                        return;
                    }
                    if count > 0 {
                        let value = if mode == "count" {
                            format!("{shown_path}:{count}")
                        } else {
                            shown_path
                        };
                        push_bounded(&mut output, value, limit, &mut omitted);
                    }
                }
            }
        })
        .map_err(|_| SearchError::Failed)?;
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

fn walker(base: &Path) -> WalkBuilder {
    let mut builder = WalkBuilder::new(base);
    builder
        .hidden(false)
        .follow_links(true)
        .require_git(false)
        .add_custom_ignore_filename(".agentignore");
    builder
}

/// The project's files as root-relative paths for the composer's `@` mentions. Ignored files and
/// `.git` are skipped like grep and glob skip them, and the scan stops at the shared budget.
/// Also returns the canonical root the paths are relative to.
pub(crate) fn project_files(root: &Path) -> Result<(PathBuf, Vec<String>, bool), ()> {
    let (root, _) = resolve_base(root, None)?;
    let mut walk = walker(&root);
    walk.filter_entry(|entry| entry.file_name() != ".git");
    let mut files = Vec::new();
    let (incomplete, limit_reached) =
        walk_budgeted(walk, CancellationToken::new(), |entry, incomplete| {
            if entry.file_type().is_some_and(|kind| kind.is_file()) {
                if let Some(path) = entry.path().strip_prefix(&root).ok().and_then(Path::to_str) {
                    files.push(path.to_owned());
                } else {
                    *incomplete = true;
                }
            }
        })?;
    Ok((root, files, incomplete || limit_reached))
}

fn walk_budgeted(
    walk: WalkBuilder,
    cancellation: CancellationToken,
    mut visit: impl FnMut(DirEntry, &mut bool),
) -> Result<(bool, bool), ()> {
    let mut incomplete = false;
    let mut budget_reached = false;
    let mut budget = ScanBudget::new(cancellation);
    for entry in walk.build() {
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

fn relative_display(root: &Path, _base: &Path, path: &Path) -> String {
    let relative = path.strip_prefix(root).unwrap_or(path);
    let relative = if relative.as_os_str().is_empty() {
        path.file_name().map(Path::new).unwrap_or(path)
    } else {
        relative
    };
    relative.to_string_lossy().replace('\\', "/")
}

pub(super) fn path_relative_to(base: &Path, path: &Path) -> String {
    path.strip_prefix(base)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/")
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

/// Writes content-mode matches directly from grep's streaming context callbacks.
struct ContentSink<'a> {
    path: &'a str,
    matcher: &'a grep_regex::RegexMatcher,
    output: &'a mut Vec<String>,
    limit: usize,
    omitted: &'a mut usize,
}

impl Sink for ContentSink<'_> {
    type Error = std::io::Error;

    fn matched(&mut self, _: &Searcher, matched: &SinkMatch<'_>) -> Result<bool, Self::Error> {
        self.push(matched.line_number(), matched.bytes(), true)?;
        Ok(true)
    }

    fn context(&mut self, _: &Searcher, context: &SinkContext<'_>) -> Result<bool, Self::Error> {
        self.push(context.line_number(), context.bytes(), false)?;
        Ok(true)
    }
}

impl ContentSink<'_> {
    fn push(
        &mut self,
        number: Option<u64>,
        bytes: &[u8],
        is_match: bool,
    ) -> Result<(), std::io::Error> {
        let number = number.ok_or_else(|| std::io::Error::other("line number unavailable"))?;
        let text = std::str::from_utf8(bytes).map_err(std::io::Error::other)?;
        if self.output.len() >= self.limit {
            *self.omitted += 1;
            return Ok(());
        }
        let text = text.trim_end_matches(['\r', '\n']);
        let text = if is_match {
            match_excerpt(self.matcher, text)
        } else {
            truncate_line(text)
        };
        let marker = if is_match { ':' } else { '-' };
        self.output
            .push(format!("{}{marker}{number}{marker}{text}", self.path));
        Ok(())
    }
}

/// Shows a long matching line as a window that contains the match.
fn match_excerpt(matcher: &grep_regex::RegexMatcher, line: &str) -> String {
    if line.chars().nth(MAX_LINE_CHARS).is_none() {
        return line.to_owned();
    }
    let at = matcher
        .find(line.as_bytes())
        .ok()
        .flatten()
        .map_or(0, |found| {
            line[..line.floor_char_boundary(found.start())]
                .chars()
                .count()
        });
    let from = at.saturating_sub(MAX_LINE_CHARS / 5);
    let mut chars = line.chars().skip(from);
    let window: String = chars.by_ref().take(MAX_LINE_CHARS).collect();
    let lead = if from > 0 { "…" } else { "" };
    let tail = if chars.next().is_some() { "…" } else { "" };
    format!("{lead}{window}{tail}")
}

fn push_bounded(output: &mut Vec<String>, value: String, limit: usize, omitted: &mut usize) {
    if output.len() < limit {
        output.push(value);
    } else {
        *omitted += 1;
    }
}

fn success(text: String) -> ToolOutcome {
    crate::tools::tool_success(text)
}
fn denied() -> ToolOutcome {
    ToolOutcome::Denied {
        reason: "project search is outside the authorized project".into(),
    }
}
#[cfg(test)]
mod tests;
