mod content_pages;
mod legacy_glob;
mod paging;
use legacy_glob::glob_sync;

use globset::{GlobBuilder, GlobMatcher};
use grep_regex::RegexMatcherBuilder;
use grep_searcher::{BinaryDetection, SearcherBuilder, sinks};
use hull_core::{ContentBlock, ProjectId, ProjectRelativePath, RunContext, ToolCall, ToolOutcome};
use ignore::WalkBuilder;
use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
};
use tokio_util::sync::CancellationToken;

const MAX_FILE_BYTES: u64 = 1_048_576;
const MAX_VISITED_ENTRIES: usize = 20_000;
const MAX_RESULTS: usize = 250;
const MAX_LINE_CHARS: usize = 500;
const MAX_DISCLOSED_OVERSIZED_PATHS: usize = 5;

pub(super) async fn grep(
    project: ProjectId,
    root: PathBuf,
    context: &RunContext,
    call: &ToolCall,
    cancellation: CancellationToken,
) -> ToolOutcome {
    if context.scope.project() != project {
        return denied();
    }
    if cancellation.is_cancelled() {
        return ToolOutcome::Unknown {
            reason: "project search was admitted but did not start".into(),
        };
    }
    let args = call.arguments();
    if args.get("output_mode").and_then(serde_json::Value::as_str) == Some("content_page") {
        return content_pages::execute(project, root, args.clone(), cancellation).await;
    }
    if args.get("cursor").is_some() {
        return tool_error(
            "grep_invalid_page",
            "cursor requires output_mode=content_page",
        );
    }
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
    let limit = bounded_limit(args.get("head_limit"), MAX_RESULTS);
    let result = tokio::task::spawn_blocking(move || {
        grep_sync(
            &root,
            path_arg.as_deref(),
            &pattern,
            glob_pattern.as_deref(),
            case_insensitive,
            context_lines,
            &mode,
            limit,
        )
    })
    .await;
    match result {
        Ok(Ok(text)) => success(text),
        Ok(Err(())) | Err(_) => {
            tool_error("search_failed", "project search could not be completed")
        }
    }
}

pub(super) async fn glob(
    project: ProjectId,
    root: PathBuf,
    context: &RunContext,
    call: &ToolCall,
    cancellation: CancellationToken,
) -> ToolOutcome {
    if context.scope.project() != project {
        return denied();
    }
    if cancellation.is_cancelled() {
        return ToolOutcome::Unknown {
            reason: "project search was admitted but did not start".into(),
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
    let limit = bounded_limit(args.get("head_limit"), MAX_RESULTS);
    let order = args
        .get("order")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("newest");
    if order == "path" {
        let cursor = args
            .get("cursor")
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned);
        return match tokio::task::spawn_blocking(move || {
            paging::glob_page(paging::GlobPageRequest {
                project,
                root: &root,
                path: path_arg.as_deref(),
                pattern: &pattern,
                limit: limit.max(1),
                scan_limit: MAX_VISITED_ENTRIES,
                cursor: cursor.as_deref(),
                cancellation: &cancellation,
            })
        })
        .await
        {
            Ok(Ok(text)) => success(text),
            Ok(Err(paging::PageError::StaleCursor)) => tool_error(
                "glob_cursor_stale",
                "glob cursor does not match this search; restart without a cursor",
            ),
            Ok(Err(paging::PageError::Cancelled)) => ToolOutcome::Unknown {
                reason: "project glob was cancelled".into(),
            },
            _ => tool_error("glob_failed", "project glob could not be completed"),
        };
    }
    if order != "newest" || args.get("cursor").is_some() {
        return tool_error(
            "glob_invalid_order",
            "continuation requires order=path; newest ordering is unpaged",
        );
    }
    match tokio::task::spawn_blocking(move || {
        glob_sync(&root, path_arg.as_deref(), &pattern, limit)
    })
    .await
    {
        Ok(Ok(text)) => success(text),
        _ => tool_error("glob_failed", "project glob could not be completed"),
    }
}

#[allow(
    clippy::too_many_arguments,
    clippy::too_many_lines,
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
        .max_matches(Some(10_000))
        .build();
    let mut output = Vec::new();
    let mut omitted = 0usize;
    let mut visited = 0usize;
    let mut truncated_walk = false;
    let mut oversized_file_count = 0usize;
    let mut oversized_paths = Vec::new();
    let walker = walker(&base);
    for entry in walker.build() {
        let Ok(entry) = entry else { continue };
        visited += 1;
        if visited > MAX_VISITED_ENTRIES {
            truncated_walk = true;
            break;
        }
        let Some(file_type) = entry.file_type() else {
            continue;
        };
        if !file_type.is_file()
            || file_type.is_symlink()
            || !is_confined_file(&canonical_root, entry.path())
        {
            continue;
        }
        if glob_matcher.as_ref().is_some_and(|matcher| {
            !matcher.is_match(relative_display(&canonical_root, entry.path()))
        }) {
            continue;
        }
        match fs::metadata(entry.path()) {
            Ok(metadata) if metadata.len() > MAX_FILE_BYTES => {
                oversized_file_count += 1;
                if oversized_paths.len() < MAX_DISCLOSED_OVERSIZED_PATHS {
                    oversized_paths.push(relative_display(&canonical_root, entry.path()));
                }
                continue;
            }
            Ok(_) => {}
            Err(_) => continue,
        }
        let mut line_numbers = BTreeSet::new();
        let mut sink = sinks::UTF8(|line_number, _line: &str| {
            if let Ok(line_number) = usize::try_from(line_number) {
                line_numbers.insert(line_number);
            }
            Ok(line_numbers.len() < 10_000)
        });
        if searcher
            .search_path(&matcher, entry.path(), &mut sink)
            .is_err()
            || line_numbers.is_empty()
        {
            continue;
        }
        let shown_path = relative_display(&canonical_root, entry.path());
        match mode {
            "count" => push_bounded(
                &mut output,
                format!("{shown_path}:{}", line_numbers.len()),
                limit,
                &mut omitted,
            ),
            "content" => {
                let Ok(text) = fs::read_to_string(entry.path()) else {
                    continue;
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
    }
    if truncated_walk {
        output.push(format!("[Search incomplete: {omitted} known results omitted; scan limit reached, additional unseen results unknown]"));
    } else if omitted > 0 {
        output.push(format!("[{omitted} results omitted]"));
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
        .follow_links(false)
        .require_git(false)
        .add_custom_ignore_filename(".agentignore");
    builder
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

fn bounded_limit(value: Option<&serde_json::Value>, maximum: usize) -> usize {
    value
        .and_then(serde_json::Value::as_u64)
        .and_then(|number| usize::try_from(number).ok())
        .unwrap_or(maximum)
        .min(maximum)
}

fn resolve_base(root: &Path, path: Option<&str>) -> Result<(PathBuf, PathBuf), ()> {
    let root = fs::canonicalize(root).map_err(|_| ())?;
    let mut base = root.clone();
    if let Some(path) = path.filter(|path| !path.is_empty() && *path != ".") {
        let relative = ProjectRelativePath::new(path.to_owned()).map_err(|_| ())?;
        for component in relative.as_str().split('/') {
            base.push(component);
            if fs::symlink_metadata(&base)
                .map_err(|_| ())?
                .file_type()
                .is_symlink()
            {
                return Err(());
            }
        }
    }
    let resolved = fs::canonicalize(&base).map_err(|_| ())?;
    if !resolved.starts_with(&root) || (!resolved.is_dir() && !resolved.is_file()) {
        return Err(());
    }
    Ok((root, resolved))
}

fn is_confined_file(root: &Path, path: &Path) -> bool {
    fs::canonicalize(path).is_ok_and(|resolved| resolved.starts_with(root) && resolved.is_file())
}

fn relative_display(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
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
fn tool_error(code: &str, message: &str) -> ToolOutcome {
    ToolOutcome::Error {
        code: code.into(),
        message: message.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::{MAX_FILE_BYTES, compile_relative_glob, glob_sync, grep_sync};
    use std::fs;

    #[test]
    fn grep_respects_ignore_files_binary_and_result_modes() {
        let temp = tempfile::tempdir().unwrap();
        fs::write(temp.path().join("visible.rs"), "first\nneedle here\nlast\n").unwrap();
        fs::write(temp.path().join("hidden.txt"), "needle hidden\n").unwrap();
        fs::write(temp.path().join(".agentignore"), "hidden.txt\n").unwrap();
        fs::write(temp.path().join("binary.dat"), b"needle\0hidden").unwrap();
        assert_eq!(
            grep_sync(
                temp.path(),
                None,
                "needle",
                None,
                false,
                0,
                "files_with_matches",
                250
            )
            .unwrap(),
            "visible.rs"
        );
        assert_eq!(
            grep_sync(
                temp.path(),
                Some("."),
                "needle",
                None,
                false,
                0,
                "files_with_matches",
                250,
            )
            .unwrap(),
            "visible.rs"
        );
        assert_eq!(
            grep_sync(
                temp.path(),
                Some(""),
                "needle",
                None,
                false,
                0,
                "files_with_matches",
                250,
            )
            .unwrap(),
            "visible.rs"
        );
        assert_eq!(
            grep_sync(temp.path(), None, "needle", None, false, 1, "content", 250).unwrap(),
            "visible.rs-1-first\nvisible.rs:2:needle here\nvisible.rs-3-last"
        );
        assert_eq!(
            grep_sync(temp.path(), None, "needle", None, false, 0, "count", 250).unwrap(),
            "visible.rs:1"
        );
    }

    #[test]
    fn grep_discloses_oversized_file_instead_of_reporting_no_matches() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("oversized.txt");
        let mut contents =
            vec![b'x'; usize::try_from(MAX_FILE_BYTES).expect("1 MiB fits usize") + 1];
        contents.extend_from_slice(b"\nneedle\n");
        fs::write(path, contents).unwrap();

        let output = grep_sync(
            temp.path(),
            None,
            "needle",
            None,
            false,
            0,
            "files_with_matches",
            250,
        )
        .unwrap();

        assert!(output.contains("oversized.txt"), "got: {output}");
        assert!(output.contains("matches may be missing"), "got: {output}");
        assert_ne!(output, "No matches.");
    }

    #[test]
    fn glob_is_confined_and_orders_newest_files_first() {
        let temp = tempfile::tempdir().unwrap();
        fs::create_dir(temp.path().join("src")).unwrap();
        fs::write(temp.path().join("src/a.rs"), "a").unwrap();
        fs::write(temp.path().join("src/b.rs"), "b").unwrap();
        let output = glob_sync(temp.path(), None, "*.rs", 250).unwrap();
        assert_eq!(
            glob_sync(temp.path(), Some("."), "*.rs", 250).unwrap(),
            output
        );
        assert_eq!(
            glob_sync(temp.path(), Some(""), "*.rs", 250).unwrap(),
            output
        );
        assert!(output.lines().all(|line| line.starts_with("src/")));
        assert_eq!(output.lines().count(), 2);
    }

    #[test]
    fn relative_globs_cannot_escape_the_project_root() {
        assert!(compile_relative_glob("../secret").is_err());
        assert!(compile_relative_glob("src/../../secret").is_err());
        assert!(compile_relative_glob("/etc/passwd").is_err());
    }
}
