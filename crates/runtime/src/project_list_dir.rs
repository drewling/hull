use crate::{
    Runtime, ToolExecutionContext,
    filesystem_scan::{LinkPolicy, ScanBudget, ScanStep, scan_budget_description},
};
use hull_core::{ContentBlock, ContentHash, ProjectId, ToolCall, ToolOutcome, ToolSchema};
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
        "description": "List a directory relative to the project root by default; absolute paths, parent components, and symlinks are followed unless the optional project-folder limit is on. When on, paths must resolve inside the selected project and symlink entries are skipped with an incomplete disclosure. Pass project_id to select another project; otherwise use the current project. If the listing is incomplete, narrow the path and retry.",
        "properties": {
            "project_id": {"type": "string"},
            "path": {"type": "string", "description": "Directory path relative to the project root unless absolute. The optional project-folder limit requires the resolved path to remain inside the selected project."},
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

#[expect(
    clippy::too_many_lines,
    reason = "Run authorization must precede target lookup, scope validation and listing."
)]
pub(crate) async fn targeted(
    runtime: &Runtime,
    context: ToolExecutionContext,
    call: &ToolCall,
    cancellation: CancellationToken,
    file_tools_limited_to_project: bool,
) -> ToolOutcome {
    let target = match call.arguments().get("project_id") {
        Some(value) => serde_json::from_value::<ProjectId>(value.clone()).ok(),
        None => context.run.project(),
    };
    let Some(target) = target else {
        if file_tools_limited_to_project && call.arguments().get("project_id").is_none() {
            return crate::file_tool_scope::refusal();
        }
        return crate::tools::tool_error("invalid_tool_arguments", "Provide a valid project_id.");
    };
    let source = context.run.project();
    let run = context.run.run;
    let record = runtime
        .run_record(source, run)
        .await
        .ok()
        .flatten()
        .filter(|record| {
            record.context == context.run
                && record.attempt == context.attempt
                && record.state == hull_core::RunState::Running
        });
    let Some(record) = record else {
        return ToolOutcome::Denied {
            reason: "the source run is no longer active".into(),
        };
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
    if let Err(outcome) = runtime
        .ensure_file_tool_paths_allowed(
            Some(target),
            Some(roster.project.root.clone()),
            call,
            file_tools_limited_to_project,
        )
        .await
    {
        return outcome;
    }
    let link_policy = LinkPolicy::for_project_limit(file_tools_limited_to_project);
    list_dir(roster.project.root, call, cancellation, link_policy).await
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
    cancellation: CancellationToken,
    link_policy: LinkPolicy,
) -> ToolOutcome {
    if cancellation.is_cancelled() {
        return ToolOutcome::Error {
            code: "outcome_unknown".into(),
            message: "directory listing was admitted but did not start".into(),
        };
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
            scan_cancellation,
            link_policy,
        )
    })
    .await
    {
        Ok(Ok(text)) => ToolOutcome::Success {
            content: vec![ContentBlock::Text { text }],
        },
        Ok(Err(())) if cancellation.is_cancelled() => ToolOutcome::Cancelled,
        _ => ToolOutcome::Error {
            code: "list_dir_failed".into(),
            message: "project directory could not be listed".into(),
        },
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "The synchronous scan needs its root, selection, bounds, cancellation and link policy."
)]
fn list_dir_sync(
    root: &Path,
    selected: Option<&str>,
    depth: usize,
    limit: usize,
    cancellation: CancellationToken,
    link_policy: LinkPolicy,
) -> Result<String, ()> {
    let base = resolve_base(root, selected)?;
    let heading = selected
        .filter(|selected| !selected.is_empty() && *selected != ".")
        .unwrap_or(".");
    let (entries, incomplete, budget_reached) =
        scan_directory(&base, depth, cancellation, link_policy)?;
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

fn is_collapsed_name(entry: &DirEntry, follow_links: bool) -> bool {
    let metadata = if follow_links {
        fs::metadata(entry.path())
    } else {
        fs::symlink_metadata(entry.path())
    };
    entry
        .file_name()
        .to_str()
        .is_some_and(|name| COLLAPSED_DIRS.contains(&name))
        && metadata.is_ok_and(|metadata| metadata.is_dir())
}

#[expect(
    clippy::too_many_lines,
    reason = "The directory walk and tree rendering share bounded scan and completeness state."
)]
fn scan_directory(
    base: &Path,
    depth: usize,
    cancellation: CancellationToken,
    link_policy: LinkPolicy,
) -> Result<(Vec<String>, bool, bool), ()> {
    let follow_links = link_policy.follows_links();
    let mut tree = Node {
        directory: true,
        ..Node::default()
    };
    insert_collapsed_children(&mut tree, base, "", follow_links);
    let mut builder = WalkBuilder::new(base);
    builder
        .hidden(false)
        .follow_links(follow_links)
        .require_git(false)
        .max_depth(Some(depth + 1))
        .add_custom_ignore_filename(".agentignore")
        .filter_entry(move |entry| !is_collapsed_name(entry, follow_links));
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
            insert_collapsed_children(&mut tree, entry.path(), &relative, follow_links);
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
    follow_links: bool,
) {
    for name in COLLAPSED_DIRS {
        let path = parent.join(name);
        let metadata = if follow_links {
            fs::metadata(&path)
        } else {
            fs::symlink_metadata(&path)
        };
        let Ok(metadata) = metadata else {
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

#[expect(
    clippy::fn_params_excessive_bools,
    reason = "These flags directly describe the directory and collapsed state of one tree node."
)]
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
            tokio_util::sync::CancellationToken::new(),
            super::LinkPolicy::Follow,
        )
    }
    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt;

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
                cancellation,
                super::LinkPolicy::Follow,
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
    fn limited_listing_skips_symlinked_external_subtrees_and_reports_incomplete() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("project");
        let outside = temp.path().join("outside");
        fs::create_dir(&root).unwrap();
        fs::create_dir(&outside).unwrap();
        fs::write(outside.join("private-name.txt"), "secret").unwrap();
        std::os::unix::fs::symlink(&outside, root.join("linked")).unwrap();
        let root = fs::canonicalize(root).unwrap();

        let output = super::list_dir_sync(
            &root,
            None,
            3,
            500,
            tokio_util::sync::CancellationToken::new(),
            super::LinkPolicy::Skip,
        )
        .unwrap();
        assert!(!output.contains("private-name.txt"));
        assert!(output.contains("incomplete"));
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
