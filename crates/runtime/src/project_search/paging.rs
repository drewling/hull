//! Explicit path-ordered pages over a fresh, ignore-aware traversal.
//!
//! This is not a filesystem snapshot. Entries inserted behind the cursor can be
//! missed and renamed entries can appear twice. Unscanned matches are unknown.
use super::{compile_relative_glob, is_confined_file, resolve_base, walker};
use hull_core::{ContentHash, ProjectId};
use serde::{Deserialize, Serialize};
use std::path::Path;
use tokio_util::sync::CancellationToken;

const MAX_PAGE_BYTES: usize = 65_536;
const MAX_CURSOR_BYTES: usize = 16_384;

#[derive(Debug)]
pub(super) enum PageError {
    Failed,
    StaleCursor,
    Cancelled,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Cursor {
    version: u8,
    scope: String,
    after: String,
}

#[derive(Serialize)]
pub(super) struct Page {
    pub paths: Vec<String>,
    pub has_more: bool,
    pub next_cursor: Option<String>,
    scanned_entries: usize,
    scanned_from: Option<String>,
    scanned_through: Option<String>,
    pub unavailable_entries: usize,
    unscanned_matches: Option<usize>,
    order: &'static str,
    consistency: &'static str,
}

#[derive(Clone, Copy)]
pub(super) struct GlobPageRequest<'a> {
    pub project: ProjectId,
    pub root: &'a Path,
    pub path: Option<&'a str>,
    pub pattern: &'a str,
    pub limit: usize,
    pub scan_limit: usize,
    pub cursor: Option<&'a str>,
    pub cancellation: &'a CancellationToken,
}

pub(super) fn glob_page(request: GlobPageRequest<'_>) -> Result<String, PageError> {
    let response =
        serde_json::to_string(&glob_page_data(request)?).map_err(|_| PageError::Failed)?;
    if response.len() > MAX_PAGE_BYTES * 2 {
        return Err(PageError::Failed);
    }
    Ok(response)
}

pub(super) fn glob_page_data(request: GlobPageRequest<'_>) -> Result<Page, PageError> {
    let (root, base) = resolve_base(request.root, request.path).map_err(|()| PageError::Failed)?;
    let matcher = compile_relative_glob(request.pattern).map_err(|()| PageError::Failed)?;
    let scope = scope_key(&request, &root, &base)?;
    let after = parse_cursor(request.cursor, &scope)?;
    let mut page = Page {
        paths: Vec::new(),
        has_more: false,
        next_cursor: None,
        scanned_entries: 0,
        scanned_from: after.clone(),
        scanned_through: after.clone(),
        unavailable_entries: 0,
        unscanned_matches: None,
        order: "path_components",
        consistency: "Fresh traversal, not a snapshot. Concurrent tree or ignore changes can skip or repeat paths. has_more means unscanned scope, not a known match count.",
    };
    let mut frontier = after.clone();
    let mut bytes = 0;
    let mut builder = walker(&base);
    builder.sort_by_file_name(std::cmp::Ord::cmp);
    for entry in builder.build() {
        if request.cancellation.is_cancelled() {
            return Err(PageError::Cancelled);
        }
        let entry = match entry {
            Ok(entry) => entry,
            Err(_) => {
                page.unavailable_entries += 1;
                continue;
            }
        };
        // Never collapse distinct non-UTF-8 names into the same lossy cursor.
        let relative = entry
            .path()
            .strip_prefix(&root)
            .ok()
            .and_then(Path::to_str)
            .ok_or(PageError::Failed)?
            .to_owned();
        if after
            .as_ref()
            .is_some_and(|after| at_or_before(&relative, after))
        {
            continue;
        }
        if page.scanned_entries >= request.scan_limit {
            page.has_more = true;
            break;
        }
        let is_match = entry
            .file_type()
            .is_some_and(|kind| kind.is_file() && !kind.is_symlink())
            && is_confined_file(&root, entry.path())
            && matcher.is_match(&relative);
        if is_match {
            // Count escaped JSON bytes, not characters or raw path bytes.
            let encoded = serde_json::to_string(&relative).map_err(|_| PageError::Failed)?;
            if encoded.len() > MAX_PAGE_BYTES {
                return Err(PageError::Failed);
            }
            if !page.paths.is_empty()
                && (page.paths.len() >= request.limit || bytes + encoded.len() > MAX_PAGE_BYTES)
            {
                page.has_more = true;
                break;
            }
            bytes += encoded.len();
            page.paths.push(relative.clone());
        }
        page.scanned_entries += 1;
        frontier = Some(relative);
    }
    page.scanned_through = frontier.clone();
    if page.has_more {
        page.next_cursor = Some(
            serde_json::to_string(&Cursor {
                version: 1,
                scope,
                after: frontier.ok_or(PageError::Failed)?,
            })
            .map_err(|_| PageError::Failed)?,
        );
    } else if page.unavailable_entries == 0 {
        page.unscanned_matches = Some(0);
    }
    Ok(page)
}

fn scope_key(request: &GlobPageRequest<'_>, root: &Path, base: &Path) -> Result<String, PageError> {
    let root = root.to_str().ok_or(PageError::Failed)?;
    let base = base.to_str().ok_or(PageError::Failed)?;
    let query = serde_json::json!({
        "project": request.project,
        "root": root,
        "base": base,
        "pattern": request.pattern.replace('\\', "/"),
        "limit": request.limit,
        "order": "path_components",
    });
    let bytes = serde_json::to_vec(&query).map_err(|_| PageError::Failed)?;
    Ok(ContentHash::sha256(&bytes).to_string())
}

fn parse_cursor(value: Option<&str>, scope: &str) -> Result<Option<String>, PageError> {
    let Some(value) = value else { return Ok(None) };
    if value.len() > MAX_CURSOR_BYTES {
        return Err(PageError::StaleCursor);
    }
    let cursor: Cursor = serde_json::from_str(value).map_err(|_| PageError::StaleCursor)?;
    if cursor.version != 1
        || cursor.scope != scope
        || cursor.after.starts_with('/')
        || cursor.after.split('/').any(|part| part == "..")
    {
        return Err(PageError::StaleCursor);
    }
    Ok(Some(cursor.after))
}

fn at_or_before(path: &str, after: &str) -> bool {
    path.split('/').cmp(after.split('/')).is_le()
}

#[cfg(test)]
mod tests;
