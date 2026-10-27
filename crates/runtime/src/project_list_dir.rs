use hull_core::{ContentBlock, ProjectId, ProjectRelativePath, RunContext, ToolCall, ToolOutcome};
use ignore::{DirEntry, WalkBuilder};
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
    let limit = bounded_limit(args.get("max_entries"), MAX_ENTRIES, MAX_ENTRIES);
    match tokio::task::spawn_blocking(move || list_dir_sync(&root, path.as_deref(), depth, limit))
        .await
    {
        Ok(Ok(text)) => ToolOutcome::Success {
            content: vec![ContentBlock::Text { text }],
        },
        _ => ToolOutcome::Error {
            code: "list_dir_failed".into(),
            message: "project directory could not be listed".into(),
        },
    }
}

fn list_dir_sync(
    root: &Path,
    selected: Option<&str>,
    depth: usize,
    limit: usize,
) -> Result<String, ()> {
    list_dir_sync_with_scan_limit(root, selected, depth, limit, MAX_VISITED_ENTRIES)
}

fn list_dir_sync_with_scan_limit(
    root: &Path,
    selected: Option<&str>,
    depth: usize,
    limit: usize,
    scan_limit: usize,
) -> Result<String, ()> {
    let (canonical_root, base) = resolve_base(root, selected)?;
    let mut tree = Node {
        directory: true,
        ..Node::default()
    };
    insert_collapsed_children(&mut tree, &canonical_root, &base, "");
    let mut entries_seen = 0usize;
    let mut walk_cutoff = false;
    let mut builder = WalkBuilder::new(&base);
    builder
        .hidden(false)
        .follow_links(false)
        .require_git(false)
        .max_depth(Some(depth + 1))
        .add_custom_ignore_filename(".agentignore")
        .filter_entry(|entry| !is_collapsed_name(entry));
    for entry in builder.build() {
        let Ok(entry) = entry else { continue };
        if entry.depth() == 0 {
            continue;
        }
        entries_seen += 1;
        if entries_seen > scan_limit {
            walk_cutoff = true;
            break;
        }
        let Some(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_symlink() || !is_confined(&canonical_root, entry.path()) {
            continue;
        }
        let rel = entry.path().strip_prefix(&base).map_err(|_| ())?;
        let relative = rel.to_string_lossy().replace('\\', "/");
        let is_directory = kind.is_dir();
        insert(&mut tree, &relative, is_directory, false);
        if is_directory && entry.depth() < depth {
            insert_collapsed_children(&mut tree, &canonical_root, entry.path(), &relative);
        }
    }
    let mut lines = Vec::new();
    let mut rendered = 0usize;
    let mut truncated = 0usize;
    render_children(
        &tree,
        0,
        depth,
        limit,
        &mut rendered,
        &mut truncated,
        &mut lines,
    );
    let heading = selected.unwrap_or(".");
    if truncated > 0 {
        if walk_cutoff {
            lines.push(format!(
                "[Known entries omitted by display limit: {truncated}; unchecked entries may remain.]"
            ));
        } else {
            lines.push(format!("[{truncated} entries omitted]"));
        }
    }
    if walk_cutoff {
        lines.push(format!(
            "[Directory listing incomplete under {heading:?}: traversal stopped at its scan limit; additional entries were not checked.]"
        ));
    }
    Ok(if lines.is_empty() {
        format!("{heading}/ (empty)")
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

fn render_children(
    node: &Node,
    indent: usize,
    max_depth: usize,
    max_entries: usize,
    rendered: &mut usize,
    truncated: &mut usize,
    lines: &mut Vec<String>,
) {
    let mut children: Vec<_> = node.children.iter().collect();
    children.sort_by(|(left_name, left), (right_name, right)| {
        right
            .directory
            .cmp(&left.directory)
            .then_with(|| left_name.cmp(right_name))
    });
    for (name, child) in children {
        if *rendered >= max_entries {
            *truncated += displayable_node_count(child, indent, max_depth);
            continue;
        }
        *rendered += 1;
        let suffix = if child.directory { "/" } else { "" };
        let collapsed = if child.collapsed { " [ignored]" } else { "" };
        lines.push(format!("{}{name}{suffix}{collapsed}", "  ".repeat(indent)));
        if child.directory && !child.collapsed && indent + 1 < max_depth {
            render_children(
                child,
                indent + 1,
                max_depth,
                max_entries,
                rendered,
                truncated,
                lines,
            );
        }
    }
}

fn displayable_node_count(node: &Node, indent: usize, max_depth: usize) -> usize {
    1 + if node.directory && !node.collapsed && indent + 1 < max_depth {
        node.children
            .values()
            .map(|child| displayable_node_count(child, indent + 1, max_depth))
            .sum()
    } else {
        0
    }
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
}
