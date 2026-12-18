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
        "description": "List a directory relative to your working folder by default; absolute paths, parent components, and symlinks are followed. Pass project_id to select another project; otherwise use the current project. When the response gives a next offset, pass it unchanged to continue. If the listing is incomplete, narrow the path and retry.",
        "properties": {
            "project_id": {"type": "string"},
            "path": {"type": "string", "description": "Directory path relative to your working folder unless absolute."},
            "depth": {"type": "integer", "minimum": 1, "maximum": MAX_DEPTH, "description": "Directory levels to list, from 1 to 5 (default 2)."},
            "max_entries": {"type": "integer", "minimum": 1, "maximum": DEFAULT_ENTRIES, "description": "Maximum entries to return, from 1 to 500. The response reports omitted entries. Scans also stop at a disclosed entry/time budget."},
            "offset": {"type": "integer", "minimum": 0, "maximum": crate::filesystem_scan::max_scan_entries(), "description": "Number of sorted entries to skip. Pass the next offset from the previous response unchanged."}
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
    let absolute = call
        .arguments()
        .get("path")
        .and_then(serde_json::Value::as_str)
        .is_some_and(|path| std::path::Path::new(path).is_absolute());
    let base = if absolute {
        roster.project.root
    } else {
        match context
            .resolve_working_folder(target, roster.project.root)
            .await
        {
            Ok(base) => base,
            Err(outcome) => return outcome,
        }
    };
    list_dir(base, call, cancellation).await
}

#[derive(Default)]
struct Node {
    directory: bool,
    collapsed: bool,
    children: BTreeMap<String, Node>,
}

async fn list_dir(root: PathBuf, call: &ToolCall, cancellation: CancellationToken) -> ToolOutcome {
    if cancellation.is_cancelled() {
        return ToolOutcome::Cancelled;
    }
    let args = call.arguments();
    let path = args
        .get("path")
        .and_then(serde_json::Value::as_str)
        .map(str::to_owned);
    let depth = bounded_limit(args.get("depth"), 2).min(MAX_DEPTH);
    let limit = bounded_limit(args.get("max_entries"), DEFAULT_ENTRIES).clamp(1, DEFAULT_ENTRIES);
    let offset = bounded_limit(args.get("offset"), 0);
    let scan_cancellation = cancellation.clone();
    match tokio::task::spawn_blocking(move || {
        list_dir_sync(
            &root,
            path.as_deref(),
            depth,
            offset,
            limit,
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
    offset: usize,
    limit: usize,
    cancellation: CancellationToken,
) -> Result<String, ()> {
    let base = resolve_base(root, selected)?;
    let heading = selected
        .filter(|selected| !selected.is_empty() && *selected != ".")
        .unwrap_or(".");
    let (entries, incomplete, budget_reached) = scan_directory(&base, depth, cancellation)?;
    let offset = offset.min(entries.len());
    let next_offset = (offset + limit).min(entries.len());
    let mut lines = entries[offset..next_offset].to_vec();
    if next_offset < entries.len() {
        let remaining = entries.len() - next_offset;
        lines.push(format!(
            "[{remaining} more. Continue with offset {next_offset}.]"
        ));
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
    Ok(if lines.is_empty() && offset > 0 {
        format!("{heading}/ (no more entries)")
    } else if lines.is_empty() {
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
    cancellation: CancellationToken,
) -> Result<(Vec<String>, bool, bool), ()> {
    let mut tree = Node {
        directory: true,
        ..Node::default()
    };
    insert_collapsed_children(&mut tree, base, "");
    let mut builder = WalkBuilder::new(base);
    builder
        .hidden(false)
        .follow_links(true)
        .require_git(false)
        .max_depth(Some(depth + 1))
        .add_custom_ignore_filename(".agentignore")
        .filter_entry(|entry| !is_collapsed_name(entry));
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
            insert_collapsed_children(&mut tree, entry.path(), &relative);
        }
    }
    let mut entries = Vec::new();
    collect_children(&tree, 0, depth, &mut entries);
    Ok((entries, incomplete, budget_reached))
}

fn insert_collapsed_children(tree: &mut Node, parent: &Path, relative_parent: &str) {
    for name in COLLAPSED_DIRS {
        let path = parent.join(name);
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
pub(crate) mod tests {

    use std::{fs, path::Path};

    fn scan(
        root: &Path,
        selected: Option<&str>,
        depth: usize,
        offset: usize,
        limit: usize,
    ) -> Result<String, ()> {
        super::list_dir_sync(
            &fs::canonicalize(root).map_err(|_| ())?,
            selected,
            depth,
            offset,
            limit,
            tokio_util::sync::CancellationToken::new(),
        )
    }

    pub(crate) fn assert_budget_exhaustion(root: &Path, entries: usize) {
        let output = scan(root, None, 2, 0, entries + 1).unwrap();
        assert!(
            output.contains("incomplete: scan budget reached"),
            "got: {output}"
        );
        assert!(output.lines().count() < entries + 1);

        let page = scan(root, None, 2, 0, 10).unwrap();
        assert!(
            page.contains("more. Continue with offset 10.]"),
            "got: {page}"
        );
        assert!(
            page.contains("incomplete: scan budget reached"),
            "got: {page}"
        );
    }

    #[test]
    fn pages_a_flat_directory_without_gaps_or_duplicates() {
        let temp = tempfile::tempdir().unwrap();
        for index in 0..501 {
            fs::write(temp.path().join(format!("entry-{index:03}")), "").unwrap();
        }

        let first = scan(temp.path(), None, 1, 0, 500).unwrap();
        let second = scan(temp.path(), None, 1, 500, 500).unwrap();
        assert!(first.contains("[1 more. Continue with offset 500.]"));
        assert!(!first.contains("incomplete"));
        assert!(!second.contains("Continue"));
        assert!(!second.contains("incomplete"));

        let listed = [&first, &second]
            .into_iter()
            .flat_map(|page| page.lines().skip(1))
            .filter(|line| !line.starts_with('['))
            .collect::<Vec<_>>();
        assert_eq!(
            listed,
            (0..501)
                .map(|index| format!("entry-{index:03}"))
                .collect::<Vec<_>>()
        );

        assert_eq!(
            scan(temp.path(), None, 1, 999, 500).unwrap(),
            "./ (no more entries)"
        );
    }
}
