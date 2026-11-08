use hull_core::{ContentBlock, ProjectId, ProjectRelativePath, RunContext, ToolCall, ToolOutcome};
use ignore::{DirEntry, WalkBuilder};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};
use tokio_util::sync::CancellationToken;

const MAX_DEPTH: usize = 5;
const DEFAULT_ENTRIES: usize = 500;
const COLLAPSED_DIRS: [&str; 5] = [".git", "node_modules", "target", "dist", ".venv"];

#[derive(Debug, Eq, PartialEq)]
enum ListDirFailure {
    Cancelled,
    Failed,
}

impl From<()> for ListDirFailure {
    fn from((): ()) -> Self {
        Self::Failed
    }
}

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
    let depth = bounded_limit(args.get("depth"), 2).min(MAX_DEPTH);
    let limit = bounded_limit(args.get("max_entries"), DEFAULT_ENTRIES).max(1);
    let scan_cancellation = cancellation.clone();
    match tokio::task::spawn_blocking(move || {
        list_dir_sync(&root, path.as_deref(), depth, limit, &scan_cancellation)
    })
    .await
    {
        Ok(Ok(text)) => ToolOutcome::Success {
            content: vec![ContentBlock::Text { text }],
        },
        Ok(Err(ListDirFailure::Cancelled)) => ToolOutcome::Cancelled,
        Ok(Err(ListDirFailure::Failed)) | Err(_) => ToolOutcome::Error {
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
    cancellation: &CancellationToken,
) -> Result<String, ListDirFailure> {
    let (canonical_root, base) = resolve_base(root, selected)?;
    let heading = selected
        .filter(|selected| !selected.is_empty() && *selected != ".")
        .unwrap_or(".");
    let (entries, incomplete) = scan_directory(&canonical_root, &base, depth, cancellation)?;
    let end = limit.min(entries.len());
    let truncated = entries.len() - end;
    let mut lines = entries[..end].to_vec();
    if truncated > 0 {
        lines.push(format!(
            "[{truncated} entries omitted; increase max_entries to see more]"
        ));
    }
    if incomplete {
        lines.push(
            "[Directory listing incomplete: one or more files or directories could not be read.]"
                .into(),
        );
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

fn scan_directory(
    canonical_root: &Path,
    base: &Path,
    depth: usize,
    cancellation: &CancellationToken,
) -> Result<(Vec<String>, bool), ListDirFailure> {
    let mut tree = Node {
        directory: true,
        ..Node::default()
    };
    insert_collapsed_children(&mut tree, canonical_root, base, "");
    let mut builder = WalkBuilder::new(base);
    builder
        .hidden(false)
        .follow_links(false)
        .require_git(false)
        .max_depth(Some(depth + 1))
        .add_custom_ignore_filename(".agentignore")
        .sort_by_file_name(std::cmp::Ord::cmp)
        .filter_entry(|entry| !is_collapsed_name(entry));
    let mut incomplete = false;
    for entry in builder.build() {
        if cancellation.is_cancelled() {
            return Err(ListDirFailure::Cancelled);
        }
        let Ok(entry) = entry else {
            incomplete = true;
            continue;
        };
        if entry.depth() == 0 {
            continue;
        }
        let Some(kind) = entry.file_type() else {
            incomplete = true;
            continue;
        };
        if kind.is_symlink() || !is_confined(canonical_root, entry.path()) {
            continue;
        }
        let rel = entry.path().strip_prefix(base).map_err(|_| ())?;
        let relative = rel.to_string_lossy().replace('\\', "/");
        let is_directory = kind.is_dir();
        insert(&mut tree, &relative, is_directory, false);
        if is_directory && entry.depth() < depth {
            insert_collapsed_children(&mut tree, canonical_root, entry.path(), &relative);
        }
    }
    if cancellation.is_cancelled() {
        return Err(ListDirFailure::Cancelled);
    }
    let mut entries = Vec::new();
    collect_children(&tree, 0, depth, &mut entries);
    Ok((entries, incomplete))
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

fn collect_children(node: &Node, indent: usize, max_depth: usize, lines: &mut Vec<String>) {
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
        lines.push(format!("{}{name}{suffix}{collapsed}", "  ".repeat(indent)));
        if child.directory && !child.collapsed && indent + 1 < max_depth {
            collect_children(child, indent + 1, max_depth, lines);
        }
    }
}

fn resolve_base(root: &Path, selected: Option<&str>) -> Result<(PathBuf, PathBuf), ()> {
    let canonical_root = fs::canonicalize(root).map_err(|_| ())?;
    let mut candidate = canonical_root.clone();
    if let Some(selected) = selected.filter(|selected| !selected.is_empty() && *selected != ".") {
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

fn bounded_limit(value: Option<&serde_json::Value>, default: usize) -> usize {
    value
        .and_then(serde_json::Value::as_u64)
        .and_then(|number| usize::try_from(number).ok())
        .unwrap_or(default)
}

#[cfg(test)]
mod tests {
    use super::{ListDirFailure, list_dir_sync as run_scan};
    use std::fs;
    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt;
    use tokio_util::sync::CancellationToken;

    fn scan(
        root: &std::path::Path,
        selected: Option<&str>,
        depth: usize,
        limit: usize,
    ) -> Result<String, ListDirFailure> {
        run_scan(root, selected, depth, limit, &CancellationToken::new())
    }

    #[test]
    fn directory_tree_is_sorted_folders_first_and_collapses_large_ignored_folders() {
        let temp = tempfile::tempdir().unwrap();
        fs::create_dir(temp.path().join("src")).unwrap();
        fs::create_dir(temp.path().join("node_modules")).unwrap();
        fs::write(temp.path().join("z.txt"), "z").unwrap();
        fs::write(temp.path().join("src/a.rs"), "a").unwrap();
        let output = scan(temp.path(), None, 2, 500).unwrap();
        assert_eq!(scan(temp.path(), Some("."), 2, 500).unwrap(), output);
        assert_eq!(scan(temp.path(), Some(""), 2, 500).unwrap(), output);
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
        let output = scan(temp.path(), None, 2, 500).unwrap();
        assert!(!output.contains("secret"));
    }

    #[test]
    fn directory_listing_reports_omitted_entries_at_the_requested_limit() {
        let temp = tempfile::tempdir().unwrap();
        fs::write(temp.path().join("a.txt"), "a").unwrap();
        fs::write(temp.path().join("b.txt"), "b").unwrap();

        let output = scan(temp.path(), None, 2, 1).unwrap();

        assert!(output.contains("a.txt"));
        assert!(output.contains("1 entries omitted; increase max_entries to see more"));
        assert!(!output.contains("b.txt"));
    }

    #[cfg(unix)]
    #[test]
    fn directory_listing_discloses_unreadable_subdirectories() {
        let temp = tempfile::tempdir().unwrap();
        let restricted = temp.path().join("restricted");
        fs::create_dir(&restricted).unwrap();
        fs::write(restricted.join("secret.txt"), "secret").unwrap();
        fs::set_permissions(&restricted, fs::Permissions::from_mode(0o0)).unwrap();

        let output = scan(temp.path(), None, 3, 500).unwrap();

        fs::set_permissions(&restricted, fs::Permissions::from_mode(0o700)).unwrap();
        assert!(output.contains("restricted/"), "got: {output}");
        assert!(
            output.contains("Directory listing incomplete"),
            "got: {output}"
        );
        assert!(!output.contains("secret.txt"), "got: {output}");
    }

    #[test]
    fn directory_listing_omission_count_respects_requested_depth() {
        let temp = tempfile::tempdir().unwrap();
        fs::create_dir(temp.path().join("a-dir")).unwrap();
        fs::create_dir_all(temp.path().join("z-dir/sub")).unwrap();
        fs::write(temp.path().join("z-dir/sub/file.txt"), "content").unwrap();

        let output = scan(temp.path(), None, 1, 1).unwrap();

        assert!(output.contains("1 entries omitted; increase max_entries to see more"));
        assert!(!output.contains("2 entries omitted; increase max_entries to see more"));
    }

    #[test]
    fn directory_listing_discloses_known_entries_omitted_by_the_requested_display_limit() {
        let temp = tempfile::tempdir().unwrap();
        for name in ["a.txt", "b.txt", "c.txt"] {
            fs::write(temp.path().join(name), name).unwrap();
        }

        let output = scan(temp.path(), None, 2, 1).unwrap();

        assert!(output.contains("2 entries omitted; increase max_entries to see more"));
    }

    #[test]
    fn directory_listing_finishes_after_the_former_scan_ceiling() {
        let temp = tempfile::tempdir().unwrap();
        let entries = 20_001;
        for index in 0..entries {
            fs::write(temp.path().join(format!("entry-{index:05}.txt")), "").unwrap();
        }

        let output = scan(temp.path(), None, 2, entries + 1).unwrap();

        assert_eq!(output.lines().count(), entries + 1);
        assert!(!output.contains("traversal stopped"));
    }

    #[test]
    fn directory_listing_worker_stops_when_cancelled() {
        let temp = tempfile::tempdir().unwrap();
        fs::write(temp.path().join("visible.txt"), "content").unwrap();
        let cancellation = CancellationToken::new();
        cancellation.cancel();

        assert_eq!(
            run_scan(temp.path(), None, 2, 500, &cancellation),
            Err(ListDirFailure::Cancelled)
        );
    }
}
