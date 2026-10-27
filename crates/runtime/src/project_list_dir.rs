use hull_core::{ContentBlock, ProjectId, ProjectRelativePath, RunContext, ToolCall, ToolOutcome};
use ignore::{DirEntry, WalkBuilder};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};
use tokio_util::sync::CancellationToken;

const MAX_DEPTH: usize = 5;
const MAX_ENTRIES: usize = 500;
const MAX_VISITED_ENTRIES: usize = 20_000;
const COLLAPSED_DIRS: [&str; 5] = [".git", "node_modules", "target", "dist", ".venv"];
const HEX: &[u8; 16] = b"0123456789abcdef";

#[derive(Default)]
struct Node {
    directory: bool,
    collapsed: bool,
    children: BTreeMap<String, Node>,
}

pub(super) async fn list_dir(
    project: ProjectId,
    root: PathBuf,
    context: &RunContext,
    call: &ToolCall,
    cancellation: CancellationToken,
) -> ToolOutcome {
    if context.scope.project() != project {
        return ToolOutcome::Denied {
            reason: "directory listing is outside the authorized project".into(),
        };
    }
    if cancellation.is_cancelled() {
        return ToolOutcome::Unknown {
            reason: "directory listing was admitted but did not start".into(),
        };
    }
    let args = call.arguments();
    let path = args
        .get("path")
        .and_then(serde_json::Value::as_str)
        .map(str::to_owned);
    let depth = bounded_limit(args.get("depth"), 2, MAX_DEPTH);
    let limit = bounded_limit(args.get("max_entries"), MAX_ENTRIES, MAX_ENTRIES).max(1);
    let cursor = args.get("cursor").cloned();
    match tokio::task::spawn_blocking(move || {
        list_dir_sync_with_cursor(
            &root,
            path.as_deref(),
            depth,
            limit,
            MAX_VISITED_ENTRIES,
            cursor.as_ref(),
        )
    })
    .await
    {
        Ok(Ok(text)) => ToolOutcome::Success {
            content: vec![ContentBlock::Text { text }],
        },
        Ok(Err(ListDirError::StaleCursor)) => ToolOutcome::Error {
            code: "list_dir_cursor_stale".into(),
            message:
                "directory listing changed or the cursor does not match; restart without a cursor"
                    .into(),
        },
        _ => ToolOutcome::Error {
            code: "list_dir_failed".into(),
            message: "project directory could not be listed".into(),
        },
    }
}

#[cfg(test)]
fn list_dir_sync(
    root: &Path,
    selected: Option<&str>,
    depth: usize,
    limit: usize,
) -> Result<String, ListDirError> {
    list_dir_sync_with_scan_limit(root, selected, depth, limit, MAX_VISITED_ENTRIES)
}

#[cfg(test)]
fn list_dir_sync_with_scan_limit(
    root: &Path,
    selected: Option<&str>,
    depth: usize,
    limit: usize,
    scan_limit: usize,
) -> Result<String, ListDirError> {
    list_dir_sync_with_cursor(root, selected, depth, limit, scan_limit, None)
}

#[derive(Debug)]
enum ListDirError {
    Failed,
    StaleCursor,
}

fn list_dir_sync_with_cursor(
    root: &Path,
    selected: Option<&str>,
    depth: usize,
    limit: usize,
    scan_limit: usize,
    cursor: Option<&serde_json::Value>,
) -> Result<String, ListDirError> {
    let (canonical_root, base) = resolve_base(root, selected).map_err(|()| ListDirError::Failed)?;
    let scope = selected.unwrap_or(".");
    let root_identity = root_identity(&canonical_root);
    let after = parse_cursor(cursor, &root_identity, scope, depth)?;
    let walk_cursor = parse_walk_cursor(cursor, &root_identity, scope, depth)?;
    let start_walk_after = walk_cursor.as_ref().map(|state| state.walk_after.clone());
    let replay_batch = walk_cursor.as_ref().is_some_and(|state| state.replay);
    let mut shown = walk_cursor
        .as_ref()
        .map_or_else(Vec::new, |state| state.shown.clone());
    let mut seen_directories = walk_cursor
        .as_ref()
        .map_or_else(Vec::new, |state| state.seen_directories.clone());
    let mut seen_collapsed = walk_cursor
        .as_ref()
        .map_or_else(Vec::new, |state| state.seen_collapsed.clone());
    let batch = scan_directory_batch(
        &canonical_root,
        &base,
        depth,
        scan_limit,
        start_walk_after.as_deref(),
    )?;
    let ScanBatch {
        mut entries,
        walk_after: batch_walk_after,
        scan_more,
    } = batch;
    entries.retain(|entry| {
        !(seen_directories.contains(&entry.path)
            || entry.collapsed && seen_collapsed.contains(&entry.path)
            || replay_batch && shown.contains(&entry.path))
    });
    let start = match after.as_deref() {
        Some(after) => entries
            .iter()
            .position(|entry| entry.path == after)
            .map(|index| index + 1)
            .ok_or(ListDirError::StaleCursor)?,
        None => 0,
    };
    // A legacy v1 cursor records display progress but has no replay state. Seed
    // that progress before emitting a v2 cursor, otherwise replaying a partially
    // displayed scan window can show rows from before the v1 cursor again.
    if walk_cursor.is_none() && after.is_some() {
        for entry in &entries[..start] {
            if !shown.contains(&entry.path) {
                shown.push(entry.path.clone());
            }
            if entry.directory && !entry.collapsed && !seen_directories.contains(&entry.path) {
                seen_directories.push(entry.path.clone());
            }
            if entry.collapsed && !seen_collapsed.contains(&entry.path) {
                seen_collapsed.push(entry.path.clone());
            }
        }
    }
    let end = start.saturating_add(limit).min(entries.len());
    let page = &entries[start..end];
    let mut lines: Vec<_> = page.iter().map(|entry| entry.line.clone()).collect();
    let truncated = entries.len().saturating_sub(end);
    let heading = scope;
    let batch_exhausted = end == entries.len();
    let has_more = !batch_exhausted || scan_more;
    let next_cursor = cursor_after_page(
        batch_walk_after.as_deref(),
        start_walk_after.as_deref(),
        page,
        batch_exhausted,
        shown,
        seen_directories,
        seen_collapsed,
    );
    append_continuation(
        &mut lines,
        page,
        truncated,
        scan_more,
        has_more,
        (&root_identity, heading, depth),
        &next_cursor,
    )?;
    if scan_more {
        lines.push(format!(
            "[Directory listing incomplete under {heading:?}: traversal stopped at its scan limit; additional entries were not checked.]"
        ));
    }
    Ok(if lines.is_empty() {
        if start > 0 {
            format!("{heading}/ (end of listing)")
        } else {
            format!("{heading}/ (empty)")
        }
    } else {
        format!("{heading}/\n{}", lines.join("\n"))
    })
}

fn is_collapsed_name(entry: &DirEntry) -> bool {
    entry.file_type().is_some_and(|kind| kind.is_dir())
        && entry
            .file_name()
            .to_str()
            .is_some_and(|name| COLLAPSED_DIRS.contains(&name))
}

struct ScanBatch {
    entries: Vec<DisplayEntry>,
    walk_after: Option<String>,
    scan_more: bool,
}

fn scan_directory_batch(
    canonical_root: &Path,
    base: &Path,
    depth: usize,
    scan_limit: usize,
    after_walk: Option<&str>,
) -> Result<ScanBatch, ListDirError> {
    let mut tree = Node {
        directory: true,
        ..Node::default()
    };
    insert_collapsed_children(&mut tree, canonical_root, base, "");
    let mut entries_seen = 0usize;
    let mut walk_after = after_walk.map(str::to_owned);
    let mut scan_more = false;
    let mut builder = WalkBuilder::new(base);
    builder
        .hidden(false)
        .follow_links(false)
        .require_git(false)
        .max_depth(Some(depth + 1))
        .add_custom_ignore_filename(".agentignore")
        .sort_by_file_name(std::cmp::Ord::cmp)
        .filter_entry(|entry| !is_collapsed_name(entry));
    for entry in builder.build() {
        let Ok(entry) = entry else { continue };
        if entry.depth() == 0 {
            continue;
        }
        let Some(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_symlink() || !is_confined(canonical_root, entry.path()) {
            continue;
        }
        let rel = entry
            .path()
            .strip_prefix(base)
            .map_err(|_| ListDirError::Failed)?;
        let relative = rel.to_string_lossy().replace('\\', "/");
        if after_walk.is_some_and(|after| walk_order_at_or_before(&relative, after)) {
            continue;
        }
        entries_seen += 1;
        if entries_seen > scan_limit {
            scan_more = true;
            break;
        }
        walk_after = Some(relative.clone());
        let is_directory = kind.is_dir();
        insert(&mut tree, &relative, is_directory, false);
        if is_directory && entry.depth() < depth {
            insert_collapsed_children(&mut tree, canonical_root, entry.path(), &relative);
        }
    }
    let mut entries = Vec::new();
    collect_children(&tree, 0, depth, "", &mut entries);
    Ok(ScanBatch {
        entries,
        walk_after,
        scan_more,
    })
}

fn cursor_after_page(
    batch_walk_after: Option<&str>,
    start_walk_after: Option<&str>,
    page: &[DisplayEntry],
    batch_exhausted: bool,
    mut shown: Vec<String>,
    mut seen_directories: Vec<String>,
    mut seen_collapsed: Vec<String>,
) -> WalkCursor {
    for entry in page {
        if entry.directory && !entry.collapsed && !seen_directories.contains(&entry.path) {
            seen_directories.push(entry.path.clone());
        }
        if entry.collapsed && !seen_collapsed.contains(&entry.path) {
            seen_collapsed.push(entry.path.clone());
        }
    }
    if batch_exhausted {
        if let Some(frontier) = batch_walk_after {
            seen_directories.retain(|path| path_is_at_or_below(frontier, path));
            seen_collapsed
                .retain(|path| !path.contains('/') || path_is_at_or_below(frontier, path));
        } else {
            seen_directories.clear();
            seen_collapsed.retain(|path| !path.contains('/'));
        }
        shown.clear();
    } else {
        for entry in page {
            if !shown.contains(&entry.path) {
                shown.push(entry.path.clone());
            }
        }
    }
    WalkCursor {
        walk_after: if batch_exhausted {
            batch_walk_after
                .or(start_walk_after)
                .unwrap_or_default()
                .to_owned()
        } else {
            start_walk_after.unwrap_or_default().to_owned()
        },
        replay: !batch_exhausted,
        shown,
        seen_directories,
        seen_collapsed,
    }
}

fn insert_collapsed_children(tree: &mut Node, root: &Path, parent: &Path, relative_parent: &str) {
    for name in COLLAPSED_DIRS {
        let path = parent.join(name);
        let Ok(metadata) = fs::symlink_metadata(&path) else {
            continue;
        };
        if !metadata.is_dir() || metadata.file_type().is_symlink() || !is_confined(root, &path) {
            continue;
        }
        let child = if relative_parent.is_empty() {
            name.to_owned()
        } else {
            format!("{relative_parent}/{name}")
        };
        insert(tree, &child, true, true);
    }
}

fn insert(root: &mut Node, path: &str, is_directory: bool, collapsed: bool) {
    let parts: Vec<_> = path.split('/').filter(|part| !part.is_empty()).collect();
    let mut current = root;
    for (index, part) in parts.iter().enumerate() {
        current = current.children.entry((*part).to_owned()).or_default();
        if index + 1 < parts.len() {
            current.directory = true;
        }
    }
    current.directory = is_directory;
    current.collapsed = collapsed;
}

struct DisplayEntry {
    path: String,
    line: String,
    directory: bool,
    collapsed: bool,
}

fn collect_children(
    node: &Node,
    indent: usize,
    max_depth: usize,
    parent_path: &str,
    entries: &mut Vec<DisplayEntry>,
) {
    let mut children: Vec<_> = node.children.iter().collect();
    children.sort_by(|(left_name, left), (right_name, right)| {
        right
            .directory
            .cmp(&left.directory)
            .then_with(|| left_name.cmp(right_name))
    });
    for (name, child) in children {
        let suffix = if child.directory { "/" } else { "" };
        let collapsed = if child.collapsed { " [ignored]" } else { "" };
        let path = if parent_path.is_empty() {
            name.clone()
        } else {
            format!("{parent_path}/{name}")
        };
        entries.push(DisplayEntry {
            path: path.clone(),
            line: format!("{}{name}{suffix}{collapsed}", "  ".repeat(indent)),
            directory: child.directory,
            collapsed: child.collapsed,
        });
        if child.directory && !child.collapsed && indent + 1 < max_depth {
            collect_children(child, indent + 1, max_depth, &path, entries);
        }
    }
}

/// Parse a v2 traversal position. `walk_after` marks the committed scan boundary and may be gone.
/// During replay it stays at the prior boundary while `shown` suppresses rows already displayed.
fn parse_walk_cursor(
    cursor: Option<&serde_json::Value>,
    root_identity: &str,
    scope: &str,
    depth: usize,
) -> Result<Option<WalkCursor>, ListDirError> {
    let Some(cursor) = cursor else {
        return Ok(None);
    };
    if cursor.get("version").and_then(serde_json::Value::as_u64) != Some(2) {
        return Ok(None);
    }
    let cursor_root = cursor.get("root").and_then(serde_json::Value::as_str);
    let cursor_scope = cursor.get("scope").and_then(serde_json::Value::as_str);
    let cursor_depth = cursor.get("depth").and_then(serde_json::Value::as_u64);
    let walk_after = cursor.get("walk_after").and_then(serde_json::Value::as_str);
    if cursor_root != Some(root_identity)
        || cursor_scope != Some(scope)
        || cursor_depth != u64::try_from(depth).ok()
        || walk_after.is_none()
    {
        return Err(ListDirError::StaleCursor);
    }
    let walk_after = walk_after.ok_or(ListDirError::StaleCursor)?;
    let extended = cursor.get("replay").is_some();
    if !walk_after.is_empty() {
        ProjectRelativePath::new(walk_after.to_owned()).map_err(|_| ListDirError::StaleCursor)?;
    } else if !extended {
        return Err(ListDirError::StaleCursor);
    }
    if !extended {
        return Ok(Some(WalkCursor {
            walk_after: walk_after.to_owned(),
            replay: false,
            shown: Vec::new(),
            seen_directories: Vec::new(),
            seen_collapsed: Vec::new(),
        }));
    }
    let replay = cursor
        .get("replay")
        .and_then(serde_json::Value::as_bool)
        .ok_or(ListDirError::StaleCursor)?;
    let shown = parse_cursor_paths(cursor.get("shown"))?;
    let seen_directories = parse_cursor_paths(cursor.get("seen_directories"))?;
    let seen_collapsed = parse_cursor_paths(cursor.get("seen_collapsed"))?;
    Ok(Some(WalkCursor {
        walk_after: walk_after.to_owned(),
        replay,
        shown,
        seen_directories,
        seen_collapsed,
    }))
}

struct WalkCursor {
    walk_after: String,
    replay: bool,
    shown: Vec<String>,
    seen_directories: Vec<String>,
    seen_collapsed: Vec<String>,
}

fn parse_cursor_paths(value: Option<&serde_json::Value>) -> Result<Vec<String>, ListDirError> {
    value
        .and_then(serde_json::Value::as_array)
        .ok_or(ListDirError::StaleCursor)?
        .iter()
        .map(|path| {
            let path = path.as_str().ok_or(ListDirError::StaleCursor)?;
            ProjectRelativePath::new(path.to_owned()).map_err(|_| ListDirError::StaleCursor)?;
            Ok(path.to_owned())
        })
        .collect()
}

fn walk_cursor_line(
    cursor_context: (&str, &str, usize),
    state: &WalkCursor,
) -> Result<String, ListDirError> {
    let (root_identity, scope, depth) = cursor_context;
    let cursor = serde_json::json!({
        "version": 2,
        "root": root_identity,
        "scope": scope,
        "depth": depth,
        "walk_after": state.walk_after,
        "replay": state.replay,
        "shown": state.shown,
        "seen_directories": state.seen_directories,
        "seen_collapsed": state.seen_collapsed,
    });
    let cursor = serde_json::to_string(&cursor).map_err(|_| ListDirError::Failed)?;
    Ok(format!("[Continue listing with cursor: {cursor}]"))
}

fn append_continuation(
    lines: &mut Vec<String>,
    page: &[DisplayEntry],
    truncated: usize,
    scan_cutoff: bool,
    has_more: bool,
    cursor_context: (&str, &str, usize),
    state: &WalkCursor,
) -> Result<(), ListDirError> {
    const FRESH_LISTING: &str = "[Directory contents can change between pages; restart without a cursor for a fresh listing.]";
    if has_more {
        if page.is_empty() {
            lines.push("[No entries were displayed at this depth; traversal continues.]".into());
        }
        lines.push(walk_cursor_line(cursor_context, state)?);
        lines.push(FRESH_LISTING.into());
    }
    if truncated > 0 {
        if scan_cutoff {
            lines.push(format!(
                "[Known entries omitted by display limit: {truncated}; unchecked entries may remain.]"
            ));
        } else {
            lines.push(format!("[{truncated} entries omitted]"));
        }
    }
    Ok(())
}

/// The walk is depth-first with byte-sorted siblings, so `a/child` is visited before
/// `a.txt`. Compare component by component rather than by whole-path bytes.
fn walk_order_at_or_before(path: &str, after: &str) -> bool {
    let mut left = path.split('/');
    let mut right = after.split('/');
    loop {
        match (left.next(), right.next()) {
            (Some(a), Some(b)) if a == b => {}
            (Some(a), Some(b)) => return a < b,
            (None, Some(_) | None) => return true,
            (Some(_), None) => return false,
        }
    }
}

fn path_is_at_or_below(path: &str, directory: &str) -> bool {
    path == directory
        || path
            .strip_prefix(directory)
            .is_some_and(|suffix| suffix.starts_with('/'))
}

fn parse_cursor(
    cursor: Option<&serde_json::Value>,
    root_identity: &str,
    scope: &str,
    depth: usize,
) -> Result<Option<String>, ListDirError> {
    let Some(cursor) = cursor else {
        return Ok(None);
    };
    if cursor.get("version").and_then(serde_json::Value::as_u64) == Some(2) {
        // Version 2 is a walk-position cursor, parsed by parse_walk_cursor.
        return Ok(None);
    }
    let version = cursor.get("version").and_then(serde_json::Value::as_u64);
    let cursor_root = cursor.get("root").and_then(serde_json::Value::as_str);
    let cursor_scope = cursor.get("scope").and_then(serde_json::Value::as_str);
    let cursor_depth = cursor.get("depth").and_then(serde_json::Value::as_u64);
    let after = cursor.get("after").and_then(serde_json::Value::as_str);
    if version != Some(1)
        || cursor_root != Some(root_identity)
        || cursor_scope != Some(scope)
        || cursor_depth != u64::try_from(depth).ok()
        || after.is_none_or(str::is_empty)
    {
        return Err(ListDirError::StaleCursor);
    }
    let after = after.ok_or(ListDirError::StaleCursor)?;
    ProjectRelativePath::new(after.to_owned()).map_err(|_| ListDirError::StaleCursor)?;
    Ok(Some(after.to_owned()))
}

fn root_identity(root: &Path) -> String {
    let digest = Sha256::digest(root.as_os_str().as_encoded_bytes());
    let mut identity = String::with_capacity(digest.len() * 2);
    for byte in digest {
        identity.push(char::from(HEX[usize::from(byte >> 4)]));
        identity.push(char::from(HEX[usize::from(byte & 0x0f)]));
    }
    identity
}

fn resolve_base(root: &Path, selected: Option<&str>) -> Result<(PathBuf, PathBuf), ()> {
    let canonical_root = fs::canonicalize(root).map_err(|_| ())?;
    let mut candidate = canonical_root.clone();
    if let Some(selected) = selected {
        let relative = ProjectRelativePath::new(selected.to_owned()).map_err(|_| ())?;
        for component in relative.as_str().split('/') {
            candidate.push(component);
            if fs::symlink_metadata(&candidate)
                .map_err(|_| ())?
                .file_type()
                .is_symlink()
            {
                return Err(());
            }
        }
    }
    let base = fs::canonicalize(candidate).map_err(|_| ())?;
    if !base.starts_with(&canonical_root) || !base.is_dir() {
        return Err(());
    }
    Ok((canonical_root, base))
}

fn is_confined(root: &Path, path: &Path) -> bool {
    fs::canonicalize(path).is_ok_and(|resolved| resolved.starts_with(root))
}

fn bounded_limit(value: Option<&serde_json::Value>, default: usize, maximum: usize) -> usize {
    value
        .and_then(serde_json::Value::as_u64)
        .and_then(|number| usize::try_from(number).ok())
        .unwrap_or(default)
        .min(maximum)
}

#[cfg(test)]
mod tests {
    use super::list_dir_sync;
    use std::fs;

    fn collect_pages(
        root: &std::path::Path,
        expected: &[&str],
        depth: usize,
        display_limit: usize,
        scan_limit: usize,
    ) -> Vec<String> {
        let mut seen = Vec::new();
        let mut cursor: Option<serde_json::Value> = None;
        for _ in 0..32 {
            let page = super::list_dir_sync_with_cursor(
                root,
                None,
                depth,
                display_limit,
                scan_limit,
                cursor.as_ref(),
            )
            .unwrap();
            for line in page.lines().map(str::trim) {
                if expected.contains(&line) {
                    seen.push(line.to_owned());
                }
            }
            match page
                .lines()
                .find_map(|line| line.strip_prefix("[Continue listing with cursor: "))
                .and_then(|line| line.strip_suffix(']'))
            {
                Some(text) => cursor = Some(serde_json::from_str(text).unwrap()),
                None => break,
            }
        }
        seen
    }

    #[test]
    fn directory_tree_is_sorted_folders_first_and_collapses_large_ignored_folders() {
        let temp = tempfile::tempdir().unwrap();
        fs::create_dir(temp.path().join("src")).unwrap();
        fs::create_dir(temp.path().join("node_modules")).unwrap();
        fs::write(temp.path().join("z.txt"), "z").unwrap();
        fs::write(temp.path().join("src/a.rs"), "a").unwrap();
        let output = list_dir_sync(temp.path(), None, 2, 500).unwrap();
        assert!(output.find("src/").unwrap() < output.find("z.txt").unwrap());
        assert!(output.contains("node_modules/ [ignored]"));
        assert!(output.contains("src/\n  a.rs"));
    }

    #[test]
    fn directory_listing_rejects_a_symlinked_subdirectory() {
        let temp = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        fs::write(outside.path().join("secret"), "secret").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(outside.path(), temp.path().join("escape")).unwrap();
        let output = list_dir_sync(temp.path(), None, 2, 500).unwrap();
        assert!(!output.contains("secret"));
    }

    #[test]
    fn directory_listing_reports_omitted_entries_at_the_requested_limit() {
        let temp = tempfile::tempdir().unwrap();
        fs::write(temp.path().join("a.txt"), "a").unwrap();
        fs::write(temp.path().join("b.txt"), "b").unwrap();

        let output = list_dir_sync(temp.path(), None, 2, 1).unwrap();

        assert!(output.contains("a.txt"));
        assert!(output.contains("[1 entries omitted]"));
        assert!(!output.contains("b.txt"));
    }

    #[test]
    fn directory_listing_omission_count_respects_requested_depth() {
        let temp = tempfile::tempdir().unwrap();
        fs::create_dir(temp.path().join("a-dir")).unwrap();
        fs::create_dir_all(temp.path().join("z-dir/sub")).unwrap();
        fs::write(temp.path().join("z-dir/sub/file.txt"), "content").unwrap();

        let output = list_dir_sync(temp.path(), None, 1, 1).unwrap();

        assert!(output.contains("[1 entries omitted]"));
        assert!(!output.contains("[2 entries omitted]"));
    }

    #[test]
    fn directory_listing_discloses_known_and_unchecked_entries_at_both_limits() {
        let temp = tempfile::tempdir().unwrap();
        for name in ["a.txt", "b.txt", "c.txt"] {
            fs::write(temp.path().join(name), name).unwrap();
        }

        let output = super::list_dir_sync_with_scan_limit(temp.path(), None, 2, 1, 2).unwrap();

        assert!(output.contains("Known entries omitted by display limit: 1"));
        assert!(output.contains("Directory listing incomplete under \".\""));
        assert!(output.contains("additional entries were not checked"));
    }

    #[test]
    fn directory_listing_discloses_scan_cutoff_without_inventing_omitted_count() {
        let temp = tempfile::tempdir().unwrap();
        fs::write(temp.path().join("a.txt"), "a").unwrap();
        fs::write(temp.path().join("b.txt"), "b").unwrap();

        let output = super::list_dir_sync_with_scan_limit(temp.path(), None, 2, 500, 1).unwrap();

        assert!(output.contains("Directory listing incomplete under \".\""));
        assert!(output.contains("additional entries were not checked"));
        assert!(!output.contains("entries omitted"));
    }

    #[test]
    fn directory_listing_continues_past_scan_cutoff_without_skips_or_repeats() {
        let temp = tempfile::tempdir().unwrap();
        let names = ["a.txt", "b.txt", "c.txt", "d.txt", "e.txt"];
        for name in names {
            fs::write(temp.path().join(name), "x").unwrap();
        }

        // Scan limit 2 forces several cutoff-bounded windows over five entries.
        let mut seen = Vec::new();
        let mut cursor: Option<serde_json::Value> = None;
        let mut saw_cutoff = false;
        for _ in 0..10 {
            let page =
                super::list_dir_sync_with_cursor(temp.path(), None, 2, 500, 2, cursor.as_ref())
                    .unwrap();
            saw_cutoff |= page.contains("traversal stopped at its scan limit");
            for name in names {
                if page.lines().any(|line| line.trim() == name) {
                    seen.push(name);
                }
            }
            match page
                .lines()
                .find_map(|line| line.strip_prefix("[Continue listing with cursor: "))
                .and_then(|line| line.strip_suffix(']'))
            {
                Some(text) => cursor = serde_json::from_str(text).ok(),
                None => break,
            }
        }

        assert!(saw_cutoff, "the windowed walk must disclose the cutoff");
        assert_eq!(
            seen, names,
            "every entry appears exactly once across windows"
        );
    }

    #[test]
    fn directory_listing_walk_cursor_does_not_skip_nested_siblings_sorting_after_a_directory() {
        let temp = tempfile::tempdir().unwrap();
        fs::create_dir(temp.path().join("a")).unwrap();
        fs::write(temp.path().join("a").join("child"), "x").unwrap();
        fs::write(temp.path().join("a.txt"), "x").unwrap();
        fs::write(temp.path().join("b.txt"), "x").unwrap();

        // Walk order is a, a/child, a.txt, b.txt; a byte comparison on "a/child" would skip a.txt.
        let mut seen = Vec::new();
        let mut cursor: Option<serde_json::Value> = None;
        for _ in 0..10 {
            let page =
                super::list_dir_sync_with_cursor(temp.path(), None, 2, 500, 1, cursor.as_ref())
                    .unwrap();
            for name in ["child", "a.txt", "b.txt"] {
                if page.lines().any(|line| line.trim() == name) {
                    seen.push(name);
                }
            }
            match page
                .lines()
                .find_map(|line| line.strip_prefix("[Continue listing with cursor: "))
                .and_then(|line| line.strip_suffix(']'))
            {
                Some(text) => cursor = serde_json::from_str(text).ok(),
                None => break,
            }
        }

        assert_eq!(seen, ["child", "a.txt", "b.txt"]);
    }

    #[test]
    fn directory_listing_walk_cursor_survives_deleting_its_path() {
        let temp = tempfile::tempdir().unwrap();
        for name in ["a.txt", "b.txt", "c.txt", "d.txt"] {
            fs::write(temp.path().join(name), "x").unwrap();
        }
        // The traversal position is after a.txt, even if that path disappears before resuming.
        let first = super::list_dir_sync_with_cursor(temp.path(), None, 2, 500, 1, None).unwrap();
        let text = first
            .lines()
            .find_map(|line| line.strip_prefix("[Continue listing with cursor: "))
            .and_then(|line| line.strip_suffix(']'))
            .unwrap();
        let cursor: serde_json::Value = serde_json::from_str(text).unwrap();
        assert_eq!(cursor["walk_after"], "a.txt");

        // Delete the cursor's own path between windows. It records a position in
        // walk order, not a requirement that the named entry still exists.
        fs::remove_file(temp.path().join("a.txt")).unwrap();
        let second = super::list_dir_sync_with_cursor(temp.path(), None, 2, 500, 1, Some(&cursor))
            .expect("a deleted walk-cursor path must not be reported as stale");
        assert!(second.lines().any(|line| line.trim() == "b.txt"));
    }

    #[test]
    fn directory_listing_rescans_collected_entries_omitted_by_display_limit() {
        let temp = tempfile::tempdir().unwrap();
        for name in ["a.txt", "b.txt", "c.txt", "d.txt"] {
            fs::write(temp.path().join(name), "x").unwrap();
        }

        let mut seen = Vec::new();
        let mut cursor: Option<serde_json::Value> = None;
        for window in 0..8 {
            let page =
                super::list_dir_sync_with_cursor(temp.path(), None, 2, 1, 2, cursor.as_ref())
                    .unwrap_or_else(|error| {
                        panic!("window {window}, cursor {cursor:?}: {error:?}")
                    });
            for line in page.lines() {
                let name = line.trim();
                if ["a.txt", "b.txt", "c.txt", "d.txt"].contains(&name) {
                    seen.push(name.to_owned());
                }
            }
            match page
                .lines()
                .find_map(|line| line.strip_prefix("[Continue listing with cursor: "))
                .and_then(|line| line.strip_suffix(']'))
            {
                Some(text) => cursor = Some(serde_json::from_str(text).unwrap()),
                None => break,
            }
        }

        assert_eq!(seen, ["a.txt", "b.txt", "c.txt", "d.txt"]);
    }

    #[test]
    fn directory_listing_upgrades_legacy_cursor_without_repeating_prior_entries() {
        let temp = tempfile::tempdir().unwrap();
        for name in ["a.txt", "b.txt", "c.txt", "d.txt"] {
            fs::write(temp.path().join(name), "x").unwrap();
        }
        let legacy_cursor = serde_json::json!({
            "version": 1,
            "root": super::root_identity(&temp.path().canonicalize().unwrap()),
            "scope": ".",
            "depth": 2,
            "after": "a.txt",
        });

        let mut seen = Vec::new();
        let mut cursor = Some(legacy_cursor);
        for _ in 0..8 {
            let page =
                super::list_dir_sync_with_cursor(temp.path(), None, 2, 1, 3, cursor.as_ref())
                    .unwrap();
            for name in ["a.txt", "b.txt", "c.txt", "d.txt"] {
                if page.lines().any(|line| line.trim() == name) {
                    seen.push(name);
                }
            }
            cursor = page
                .lines()
                .find_map(|line| line.strip_prefix("[Continue listing with cursor: "))
                .and_then(|line| line.strip_suffix(']'))
                .and_then(|text| serde_json::from_str(text).ok());
            if cursor.is_none() {
                break;
            }
        }

        assert_eq!(seen, ["b.txt", "c.txt", "d.txt"]);
    }

    #[test]
    fn directory_listing_does_not_skip_files_after_directory_first_display() {
        let temp = tempfile::tempdir().unwrap();
        fs::write(temp.path().join("a.txt"), "x").unwrap();
        fs::create_dir(temp.path().join("b")).unwrap();
        fs::write(temp.path().join("c.txt"), "x").unwrap();

        let mut seen = Vec::new();
        let mut cursor: Option<serde_json::Value> = None;
        for _ in 0..8 {
            let page =
                super::list_dir_sync_with_cursor(temp.path(), None, 2, 1, 2, cursor.as_ref())
                    .unwrap();
            for line in page.lines().map(str::trim) {
                if ["a.txt", "b/", "c.txt"].contains(&line) {
                    seen.push(line.to_owned());
                }
            }
            match page
                .lines()
                .find_map(|line| line.strip_prefix("[Continue listing with cursor: "))
                .and_then(|line| line.strip_suffix(']'))
            {
                Some(text) => cursor = Some(serde_json::from_str(text).unwrap()),
                None => break,
            }
        }

        assert_eq!(seen, ["b/", "a.txt", "c.txt"]);
    }

    #[test]
    fn directory_listing_continues_nested_entries_exactly_once_at_both_limits() {
        let temp = tempfile::tempdir().unwrap();
        fs::create_dir_all(temp.path().join("a/nested")).unwrap();
        fs::write(temp.path().join("a/nested/one.txt"), "x").unwrap();
        fs::write(temp.path().join("a/nested/two.txt"), "x").unwrap();
        fs::write(temp.path().join("z.txt"), "x").unwrap();

        let seen = collect_pages(
            temp.path(),
            &["a/", "nested/", "one.txt", "two.txt", "z.txt"],
            3,
            1,
            2,
        );

        assert_eq!(seen, ["a/", "nested/", "one.txt", "two.txt", "z.txt"]);
    }

    #[test]
    fn directory_listing_continues_after_empty_depth_filtered_scan_window() {
        let temp = tempfile::tempdir().unwrap();
        fs::create_dir(temp.path().join("a")).unwrap();
        for index in 0..4 {
            fs::write(temp.path().join("a").join(format!("child-{index}")), "x").unwrap();
        }
        fs::write(temp.path().join("b.txt"), "x").unwrap();

        let seen = collect_pages(temp.path(), &["a/", "b.txt"], 1, 1, 2);

        assert_eq!(seen, ["a/", "b.txt"]);
    }

    #[test]
    fn directory_listing_continues_collapsed_entries_exactly_once_at_both_limits() {
        let temp = tempfile::tempdir().unwrap();
        fs::create_dir_all(temp.path().join(".git")).unwrap();
        fs::create_dir_all(temp.path().join("a/.git")).unwrap();
        fs::write(temp.path().join("a/file.txt"), "x").unwrap();
        fs::write(temp.path().join("z.txt"), "x").unwrap();

        let seen = collect_pages(
            temp.path(),
            &[
                ".git/ [ignored]",
                "a/",
                ".git/ [ignored]",
                "file.txt",
                "z.txt",
            ],
            2,
            1,
            2,
        );

        assert_eq!(
            seen,
            [
                ".git/ [ignored]",
                "a/",
                ".git/ [ignored]",
                "file.txt",
                "z.txt"
            ]
        );
    }

    #[test]
    fn directory_listing_continues_after_display_page() {
        let temp = tempfile::tempdir().unwrap();
        for index in 0..501 {
            fs::write(temp.path().join(format!("file-{index:03}.txt")), "content").unwrap();
        }

        let first =
            super::list_dir_sync_with_cursor(temp.path(), None, 2, 500, 20_000, None).unwrap();

        assert!(first.contains("file-000.txt"));
        assert!(first.contains("file-499.txt"));
        assert!(!first.contains("file-500.txt"));
        let cursor = first
            .lines()
            .find_map(|line| line.strip_prefix("[Continue listing with cursor: "))
            .and_then(|line| line.strip_suffix(']'))
            .and_then(|cursor| serde_json::from_str(cursor).ok())
            .expect("first page includes a parseable continuation cursor");

        let second =
            super::list_dir_sync_with_cursor(temp.path(), None, 2, 500, 20_000, Some(&cursor))
                .unwrap();

        assert!(second.contains("file-500.txt"));
        assert!(!second.contains("file-000.txt"));
        assert!(!second.contains("Continue listing"));
    }

    #[test]
    fn directory_listing_cursor_is_bound_to_scope_and_depth() {
        let temp = tempfile::tempdir().unwrap();
        fs::write(temp.path().join("a.txt"), "a").unwrap();
        fs::write(temp.path().join("b.txt"), "b").unwrap();
        let cursor = serde_json::json!({
            "version": 1,
            "root": super::root_identity(&temp.path().canonicalize().unwrap()),
            "scope": ".",
            "depth": 2,
            "after": "a.txt",
        });

        assert!(
            super::list_dir_sync_with_cursor(temp.path(), None, 2, 1, 20_000, Some(&cursor),)
                .is_ok()
        );
        fs::create_dir(temp.path().join("subdir")).unwrap();
        assert!(matches!(
            super::list_dir_sync_with_cursor(
                temp.path(),
                Some("subdir"),
                2,
                1,
                20_000,
                Some(&cursor),
            ),
            Err(super::ListDirError::StaleCursor)
        ));
        assert!(matches!(
            super::list_dir_sync_with_cursor(temp.path(), None, 1, 1, 20_000, Some(&cursor),),
            Err(super::ListDirError::StaleCursor)
        ));
    }

    #[test]
    fn directory_listing_cursor_is_bound_to_project_root() {
        let first_root = tempfile::tempdir().unwrap();
        let second_root = tempfile::tempdir().unwrap();
        for root in [first_root.path(), second_root.path()] {
            fs::write(root.join("a.txt"), "a").unwrap();
            fs::write(root.join("b.txt"), "b").unwrap();
        }
        let first_page =
            super::list_dir_sync_with_cursor(first_root.path(), None, 2, 1, 20_000, None).unwrap();
        let cursor = first_page
            .lines()
            .find_map(|line| line.strip_prefix("[Continue listing with cursor: "))
            .and_then(|line| line.strip_suffix(']'))
            .and_then(|cursor| serde_json::from_str(cursor).ok())
            .expect("first page includes a parseable continuation cursor");

        assert!(matches!(
            super::list_dir_sync_with_cursor(second_root.path(), None, 2, 1, 20_000, Some(&cursor),),
            Err(super::ListDirError::StaleCursor)
        ));
    }
}
