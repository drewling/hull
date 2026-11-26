use crate::{
    Runtime, ToolExecutionContext,
    filesystem_scan::{ScanBudget, ScanStep, scan_budget_description},
};
use hull_core::{ContentHash, ProjectId, ToolCall, ToolOutcome, ToolSchema};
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
        "description": "List a directory relative to the project root by default; absolute paths, parent components, and symlinks are followed. Pass project_id to select another project; otherwise use the current project. If the listing is incomplete, narrow the path and retry.",
        "properties": {
            "project_id": {"type": "string"},
            "path": {"type": "string", "description": "Directory path relative to the project root unless absolute."},
            "depth": {"type": "integer"},
            "max_entries": {"type": "integer", "description": "Maximum entries to return, from 1 to 500. The response reports omitted entries. Scans also stop at a disclosed entry/time budget."}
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
    } else if record.context.owner != runtime.hull_seat_id() {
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
    let file_limit = match runtime.project_file_tool_limit_enabled().await {
        Ok(limit) => limit,
        Err(_) => {
            return crate::tools::tool_error(
                "file_limit_unavailable",
                "Could not check the file-tool limit. Retry.",
            );
        }
    };
    list_dir(roster.project.root, call, file_limit, cancellation).await
}

#[derive(Default)]
struct Node {
    directory: bool,
    collapsed: bool,
    children: BTreeMap<String, Node>,
}

async fn list_dir(
    root: PathBuf,
    call: &ToolCall,
    file_limit: bool,
    cancellation: CancellationToken,
) -> ToolOutcome {
    if cancellation.is_cancelled() {
        return ToolOutcome::Cancelled;
    }
    let args = call.arguments();
    let valid_path = args.get("path").is_none_or(|path| path.as_str().is_some());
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
    let scan_cancellation = cancellation.clone();
    match tokio::task::spawn_blocking(move || {
        list_dir_sync(
            &root,
            path.as_deref(),
            depth,
            limit,
            file_limit,
            scan_cancellation,
        )
    })
    .await
    {
        Ok(Ok(text)) => crate::tools::tool_success(text),
        Ok(Err(())) if cancellation.is_cancelled() => ToolOutcome::Cancelled,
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
    file_limit: bool,
    cancellation: CancellationToken,
) -> Result<String, ()> {
    let base = resolve_base(root, selected)?;
    let canonical_root = fs::canonicalize(root).map_err(|_| ())?;
    if file_limit && !base.starts_with(&canonical_root) {
        return Err(());
    }
    let heading = selected
        .filter(|selected| !selected.is_empty() && *selected != ".")
        .unwrap_or(".");
    let (entries, incomplete, budget_reached) = scan_directory(
        &base,
        depth,
        file_limit.then_some(&canonical_root),
        cancellation,
    )?;
    let end = limit.min(entries.len());
    let truncated = entries.len() - end;
    let mut lines = entries[..end].to_vec();
    if truncated > 0 {
        let guidance = if budget_reached {
            "list a narrower path to see more"
        } else if limit < DEFAULT_ENTRIES {
            "increase max_entries to see more"
        } else {
            "list a narrower path to see more"
        };
        if incomplete || budget_reached {
            lines.push(format!(
                "[At least {truncated} scanned entries omitted; {guidance}]"
            ));
        } else {
            lines.push(format!("[{truncated} entries omitted; {guidance}]"));
        }
    }
    if budget_reached {
        lines.push(format!(
            "[Directory listing incomplete: {}; entries may be missing. Narrow the path and retry.]",
            scan_budget_description()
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
    entry
        .file_name()
        .to_str()
        .is_some_and(|name| COLLAPSED_DIRS.contains(&name))
        && fs::metadata(entry.path()).is_ok_and(|metadata| metadata.is_dir())
}

fn scan_directory(
    base: &Path,
    depth: usize,
    root_limit: Option<&Path>,
    cancellation: CancellationToken,
) -> Result<(Vec<String>, bool, bool), ()> {
    let mut tree = Node {
        directory: true,
        ..Node::default()
    };
    insert_collapsed_children(&mut tree, base, "", root_limit);
    let mut builder = WalkBuilder::new(base);
    let root_limit_owned = root_limit.map(Path::to_path_buf);
    builder
        .hidden(false)
        .follow_links(true)
        .require_git(false)
        .max_depth(Some(depth + 1))
        .add_custom_ignore_filename(".agentignore")
        .filter_entry(move |entry| {
            !is_collapsed_name(entry)
                && root_limit_owned.as_deref().is_none_or(|root| {
                    crate::project_root::file_tool_path_within_root(root, entry.path())
                })
        });
    let mut incomplete = false;
    let mut budget_reached = false;
    let mut budget = ScanBudget::new(cancellation);
    for entry in builder.build() {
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
        if entry.depth() == 0 {
            continue;
        }
        let metadata = match fs::metadata(entry.path()) {
            Ok(metadata) => metadata,
            Err(_) => {
                incomplete = true;
                continue;
            }
        };
        if !metadata.is_file() && !metadata.is_dir() {
            continue;
        }
        let rel = entry.path().strip_prefix(base).map_err(|_| ())?;
        let relative = rel.to_string_lossy().replace('\\', "/");
        let is_directory = metadata.is_dir();
        insert(&mut tree, &relative, is_directory, false);
        if is_directory && entry.depth() < depth {
            insert_collapsed_children(&mut tree, entry.path(), &relative, root_limit);
        }
    }
    let mut entries = Vec::new();
    collect_children(&tree, 0, depth, &mut entries);
    Ok((entries, incomplete, budget_reached))
}

fn insert_collapsed_children(
    tree: &mut Node,
    parent: &Path,
    relative_parent: &str,
    root_limit: Option<&Path>,
) {
    for name in COLLAPSED_DIRS {
        let path = parent.join(name);
        if root_limit
            .is_some_and(|root| !crate::project_root::file_tool_path_within_root(root, &path))
        {
            continue;
        }
        let Ok(metadata) = fs::metadata(&path) else {
            continue;
        };
        if !metadata.is_dir() {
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

fn resolve_base(root: &Path, selected: Option<&str>) -> Result<PathBuf, ()> {
    hull_store::validate_project_root(root).map_err(|_| ())?;
    let canonical_root = fs::canonicalize(root).map_err(|_| ())?;
    let candidate = selected
        .filter(|selected| !selected.is_empty() && *selected != ".")
        .map_or_else(
            || canonical_root.clone(),
            |selected| canonical_root.join(selected),
        );
    let base = fs::canonicalize(candidate).map_err(|_| ())?;
    if !base.is_dir() {
        return Err(());
    }
    Ok(base)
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
            false,
            tokio_util::sync::CancellationToken::new(),
        )
    }
    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn limited_listing_skips_escaping_symlinks_but_follows_internal_links() {
        use std::os::unix::fs::symlink;
        let root = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        fs::create_dir(root.path().join("inside")).unwrap();
        fs::write(root.path().join("inside/visible.txt"), "ok").unwrap();
        fs::write(outside.path().join("secret.txt"), "secret").unwrap();
        symlink(root.path().join("inside"), root.path().join("internal")).unwrap();
        symlink(outside.path(), root.path().join("escape")).unwrap();
        let text = super::list_dir_sync(
            &fs::canonicalize(root.path()).unwrap(),
            None,
            2,
            500,
            true,
            tokio_util::sync::CancellationToken::new(),
        )
        .unwrap();
        assert!(text.contains("internal/\n  visible.txt"));
        assert!(!text.contains("escape") && !text.contains("secret"));
    }

    #[test]
    fn directory_listing_stops_when_scan_cancellation_is_requested() {
        let temp = tempfile::tempdir().unwrap();
        fs::write(temp.path().join("entry.txt"), "").unwrap();
        let cancellation = tokio_util::sync::CancellationToken::new();
        cancellation.cancel();

        assert!(
            super::list_dir_sync(
                &fs::canonicalize(temp.path()).unwrap(),
                None,
                2,
                500,
                false,
                cancellation,
            )
            .is_err()
        );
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

    #[cfg(unix)]
    #[test]
    fn directory_listing_follows_symlinks_and_accepts_parent_and_absolute_paths() {
        let scratch = tempfile::tempdir().unwrap();
        let root = scratch.path().join("project");
        let sibling = scratch.path().join("sibling");
        fs::create_dir(&root).unwrap();
        fs::create_dir(&sibling).unwrap();
        fs::write(sibling.join("secret.txt"), "secret").unwrap();
        std::os::unix::fs::symlink(&sibling, root.join("linked")).unwrap();

        for path in ["../sibling", sibling.to_str().unwrap(), "linked"] {
            let output = scan(&root, Some(path), 2, 500).unwrap();
            assert!(output.contains("secret.txt"), "{path}: {output}");
        }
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
    fn directory_listing_discloses_scan_budget_exhaustion() {
        let temp = tempfile::tempdir().unwrap();
        let entries = crate::filesystem_scan::max_scan_entries() + 64;
        for index in 0..entries {
            fs::write(temp.path().join(format!("entry-{index:05}.txt")), "").unwrap();
        }

        let output = scan(temp.path(), None, 2, entries + 1).unwrap();

        assert!(
            output.contains("incomplete: scan budget reached"),
            "got: {output}"
        );
        assert!(output.lines().count() < entries + 1);
    }
}
