use crate::{Runtime, ToolExecutionContext};
use hull_core::{
    ContentBlock, ContentHash, ProjectId, ProjectRelativePath, ToolCall, ToolOutcome, ToolSchema,
};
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

pub(crate) fn schema() -> ToolSchema {
    let schema = serde_json::json!({
        "type": "object",
        "description": "List a project directory. Pass project_id to select another project; otherwise use the current project.",
        "properties": {
            "project_id": {"type": "string"},
            "path": {"type": "string"},
            "depth": {"type": "integer"},
            "max_entries": {"type": "integer", "description": "Maximum entries to return, from 1 to 500. The response reports omitted entries."}
        },
        "additionalProperties": false
    });
    ToolSchema {
        name: "project.list_dir".into(),
        version: 1,
        schema_hash: ContentHash::sha256(schema.to_string().as_bytes()),
        schema,
    }
}

pub(crate) async fn targeted(
    runtime: &Runtime,
    context: ToolExecutionContext,
    call: &ToolCall,
    cancellation: CancellationToken,
) -> ToolOutcome {
    let target = match call.arguments().get("project_id") {
        Some(value) => serde_json::from_value::<ProjectId>(value.clone()).ok(),
        None => context.run.project(),
    };
    let Some(target) = target else {
        return crate::tools::tool_error("invalid_tool_arguments", "Provide a valid project_id.");
    };
    let source = context.run.project();
    let run = context.run.run;
    let record = match runtime.run_record(source, run).await {
        Ok(Some(record))
            if record.context == context.run
                && record.attempt == context.attempt
                && record.state == hull_core::RunState::Running =>
        {
            record
        }
        _ => {
            return ToolOutcome::Denied {
                reason: "the source run is no longer active".into(),
            };
        }
    };
    if source.is_some() {
        let owner = record.context.owner;
        let attempt = record.attempt;
        if runtime
            .store_call(move |store| store.run_source_task(run, attempt, owner))
            .await
            .is_err()
        {
            return ToolOutcome::Denied {
                reason: "the source run is no longer authorized".into(),
            };
        }
    } else if record.context.owner != hull_core::SeatId::HULL_LEAD {
        return ToolOutcome::Denied {
            reason: "the host run is not authorized".into(),
        };
    }
    let roster = match runtime.project_roster_internal(target, 1).await {
        Ok(roster) => roster,
        Err(_) => {
            return crate::tools::tool_error(
                "project_unavailable",
                "The target project is unavailable.",
            );
        }
    };
    list_dir(roster.project.root, call, cancellation).await
}

#[derive(Default)]
struct Node {
    directory: bool,
    collapsed: bool,
    children: BTreeMap<String, Node>,
}

async fn list_dir(root: PathBuf, call: &ToolCall, cancellation: CancellationToken) -> ToolOutcome {
    if cancellation.is_cancelled() {
        return ToolOutcome::Error {
            code: "outcome_unknown".into(),
            message: "directory listing was admitted but did not start".into(),
        };
    }
    let args = call.arguments();
    let valid_path = args.get("path").is_none_or(|path| {
        path.as_str().is_some_and(|path| {
            path.is_empty() || path == "." || ProjectRelativePath::new(path.to_owned()).is_ok()
        })
    });
    let valid_limits = [("depth", 5), ("max_entries", 500)]
        .into_iter()
        .all(|(name, max)| {
            args.get(name)
                .is_none_or(|value| value.as_u64().is_some_and(|n| (1..=max).contains(&n)))
        });
    if !valid_path || !valid_limits {
        return crate::tools::tool_error(
            "invalid_tool_arguments",
            "The directory path or limits are invalid.",
        );
    }
    let path = args
        .get("path")
        .and_then(serde_json::Value::as_str)
        .map(str::to_owned);
    let depth = bounded_limit(args.get("depth"), 2).min(MAX_DEPTH);
    let limit = bounded_limit(args.get("max_entries"), DEFAULT_ENTRIES).max(1);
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
    let (canonical_root, base) = resolve_base(root, selected)?;
    let heading = selected
        .filter(|selected| !selected.is_empty() && *selected != ".")
        .unwrap_or(".");
    let (entries, incomplete) = scan_directory(&canonical_root, &base, depth)?;
    let end = limit.min(entries.len());
    let truncated = entries.len() - end;
    let mut lines = entries[..end].to_vec();
    if truncated > 0 {
        let guidance = if limit < DEFAULT_ENTRIES {
            "increase max_entries to see more"
        } else {
            "list a narrower path to see more"
        };
        lines.push(format!("[{truncated} entries omitted; {guidance}]"));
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
) -> Result<(Vec<String>, bool), ()> {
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
    if canonical_root != root {
        return Err(());
    }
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
    use std::{fs, path::Path};

    fn scan(root: &Path, selected: Option<&str>, depth: usize, limit: usize) -> Result<String, ()> {
        super::list_dir_sync(
            &fs::canonicalize(root).map_err(|_| ())?,
            selected,
            depth,
            limit,
        )
    }
    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt;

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
    fn directory_listing_reports_exact_omission_count_at_display_limit() {
        let temp = tempfile::tempdir().unwrap();
        for name in ["a.txt", "b.txt", "c.txt"] {
            fs::write(temp.path().join(name), name).unwrap();
        }

        let output = scan(temp.path(), None, 2, 1).unwrap();

        assert!(output.contains("a.txt"));
        assert!(output.contains("2 entries omitted; increase max_entries to see more"));
        assert!(!output.contains("b.txt"));
        assert!(!output.contains("c.txt"));
    }

    #[test]
    fn capped_directory_listing_recommends_narrowing_the_path() {
        let temp = tempfile::tempdir().unwrap();
        for index in 0..501 {
            fs::write(temp.path().join(format!("entry-{index:03}.txt")), "").unwrap();
        }
        let output = scan(temp.path(), None, 1, 500).unwrap();
        assert!(output.contains("1 entries omitted; list a narrower path to see more"));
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
        assert!(output.contains("entry-20000.txt"));
    }
}
