//! Opt-in content pages compose bounded path traversal with version-pinned file pages.
mod file;
#[cfg(test)]
mod tests;

use super::paging::{GlobPageRequest, PageError, glob_page_data};
use super::resolve_base;
use hull_core::{ContentHash, ProjectId};
use serde::{Deserialize, Serialize};
use std::path::Path;
use tokio_util::sync::CancellationToken;

#[derive(Clone, Copy)]
pub(super) struct Request<'a> {
    pub project: ProjectId,
    pub root: &'a Path,
    pub path: Option<&'a str>,
    pub pattern: &'a str,
    pub glob: Option<&'a str>,
    pub case_insensitive: bool,
    pub limit: usize,
    pub cursor: Option<&'a str>,
    pub cancellation: &'a CancellationToken,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Cursor {
    version: u8,
    scope: String,
    traversal: Option<String>,
    file: Option<FilePosition>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct FilePosition {
    path: String,
    version: String,
    line: u64,
    byte_in_line: usize,
}

#[derive(Serialize)]
struct Page {
    segments: Vec<Segment>,
    has_more: bool,
    next_cursor: Option<String>,
    consistency: &'static str,
}

#[derive(Serialize)]
struct Segment {
    path: String,
    version: String,
    line: u64,
    byte_in_line: usize,
    text: String,
    line_has_more: bool,
}

pub(super) async fn execute(
    project: ProjectId,
    root: std::path::PathBuf,
    args: serde_json::Value,
    cancellation: CancellationToken,
) -> hull_core::ToolOutcome {
    if args
        .get("context")
        .is_some_and(|value| value.as_u64() != Some(0))
    {
        return super::tool_error(
            "grep_invalid_page",
            "content_page returns matching line segments without context; use context=0",
        );
    }
    match tokio::task::spawn_blocking(move || {
        page(&Request {
            project,
            root: &root,
            path: args.get("path").and_then(serde_json::Value::as_str),
            pattern: args
                .get("pattern")
                .and_then(serde_json::Value::as_str)
                .unwrap_or_default(),
            glob: args.get("glob").and_then(serde_json::Value::as_str),
            case_insensitive: args
                .get("case_insensitive")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false),
            limit: super::bounded_limit(args.get("head_limit"), super::MAX_RESULTS).max(1),
            cursor: args.get("cursor").and_then(serde_json::Value::as_str),
            cancellation: &cancellation,
        })
    })
    .await
    {
        Ok(Ok(text)) => super::success(text),
        Ok(Err(PageError::StaleCursor)) => super::tool_error(
            "grep_cursor_stale",
            "Content or query changed, or cursor is invalid. Restart without cursor.",
        ),
        Ok(Err(PageError::Cancelled)) => hull_core::ToolOutcome::Unknown {
            reason: "project content search cancelled".into(),
        },
        _ => super::tool_error(
            "grep_page_failed",
            "Content search page failed; no complete result claimed. Files must be readable and matching lines UTF-8 within the 8 MiB search buffer. Narrow the path or use project.file_read for bounded inspection.",
        ),
    }
}

pub(super) fn page(request: &Request<'_>) -> Result<String, PageError> {
    let (root, base) = resolve_base(request.root, request.path).map_err(|()| PageError::Failed)?;
    let scope = serde_json::to_vec(&serde_json::json!({
        "project": request.project,
        "root": root.to_str().ok_or(PageError::Failed)?,
        "base": base.to_str().ok_or(PageError::Failed)?,
        "pattern": request.pattern,
        "glob": request.glob.unwrap_or("**/*").replace('\\', "/"),
        "case_insensitive": request.case_insensitive,
        "limit": request.limit,
        "order": "path_components_content_segments",
    }))
    .map_err(|_| PageError::Failed)?;
    let scope = ContentHash::sha256(&scope).to_string();
    let mut cursor = parse_cursor(request.cursor, &scope)?;
    let traversal = glob_page_data(GlobPageRequest {
        project: request.project,
        root: &root,
        path: request.path,
        pattern: request.glob.unwrap_or("**/*"),
        limit: 1,
        scan_limit: super::MAX_VISITED_ENTRIES,
        cursor: cursor.traversal.as_deref(),
        cancellation: request.cancellation,
    })?;
    if traversal.unavailable_entries != 0 {
        return Err(PageError::Failed);
    }
    let Some(path) = traversal.paths.into_iter().next() else {
        if cursor.file.is_some() {
            return Err(PageError::StaleCursor);
        }
        cursor.traversal = traversal.next_cursor;
        return encode(Vec::new(), &cursor, traversal.has_more);
    };
    if cursor
        .file
        .as_ref()
        .is_some_and(|position| position.path != path)
    {
        return Err(PageError::StaleCursor);
    }
    let (segments, position) = file::search(request, &root, &path, cursor.file.as_ref())?;
    cursor.file = position;
    if cursor.file.is_none() {
        cursor.traversal = traversal.next_cursor;
    }
    let more = cursor.file.is_some() || cursor.traversal.is_some();
    encode(segments, &cursor, more)
}

fn parse_cursor(value: Option<&str>, scope: &str) -> Result<Cursor, PageError> {
    let Some(value) = value else {
        return Ok(Cursor {
            version: 1,
            scope: scope.into(),
            traversal: None,
            file: None,
        });
    };
    if value.len() > 32768 {
        return Err(PageError::StaleCursor);
    }
    let cursor: Cursor = serde_json::from_str(value).map_err(|_| PageError::StaleCursor)?;
    if cursor.version != 1
        || cursor.scope != scope
        || (cursor.file.is_none() && cursor.traversal.is_none())
    {
        return Err(PageError::StaleCursor);
    }
    Ok(cursor)
}

fn encode(segments: Vec<Segment>, cursor: &Cursor, more: bool) -> Result<String, PageError> {
    let next_cursor = more
        .then(|| serde_json::to_string(cursor))
        .transpose()
        .map_err(|_| PageError::Failed)?;
    let page = Page {
        segments,
        has_more: more,
        next_cursor,
        consistency: "Fresh traversal, not a snapshot. One file per page; empty pages can have continuation. Concurrent tree or ignore changes can skip or repeat files. File continuation requires the same observed content hash. has_more means unscanned scope, not known matches. Matching UTF-8 lines are segmented without truncation; context is not included.",
    };
    let text = serde_json::to_string(&page).map_err(|_| PageError::Failed)?;
    if text.len() > 131_072 {
        return Err(PageError::Failed);
    }
    Ok(text)
}
