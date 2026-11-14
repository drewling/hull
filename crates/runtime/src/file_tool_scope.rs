use crate::{Runtime, project_apply_patch, project_file_write::resolve_project_mutation_target};
use hull_core::{ProjectId, ToolCall, ToolOutcome};
use std::{
    fs,
    path::{Component, Path, PathBuf},
};

const REFUSAL: &str = "File tools are limited to the selected project's folder. Name a project, or turn off the limit.";

pub(crate) fn load_limit_preference(artifact_root: &Path) -> bool {
    let settings_directory = if artifact_root
        .file_name()
        .is_some_and(|name| name == "artifacts")
    {
        artifact_root.parent().unwrap_or(artifact_root)
    } else {
        artifact_root
    };
    fs::read(settings_directory.join("preferences.json"))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
        .and_then(|value| value.get("limit_file_tools_to_project")?.as_bool())
        .unwrap_or(false)
}

impl Runtime {
    pub(super) async fn ensure_file_tool_paths_allowed(
        &self,
        default_project: Option<ProjectId>,
        default_root: Option<PathBuf>,
        call: &ToolCall,
        enabled: bool,
    ) -> Result<(), ToolOutcome> {
        if !enabled || !is_file_tool(call.name()) {
            return Ok(());
        }
        let project = if call.name() == "project.list_dir" {
            match call.arguments().get("project_id") {
                Some(value) => match serde_json::from_value::<ProjectId>(value.clone()) {
                    Ok(project) => Some(project),
                    Err(_) => return Ok(()),
                },
                None => default_project,
            }
        } else {
            default_project
        };
        let Some(project) = project else {
            return Err(refusal());
        };
        let root = match default_root {
            Some(root) if default_project == Some(project) => root,
            _ => match self.project_roster_internal(project, 1).await {
                Ok(roster) => roster.project.root,
                Err(_) => return Err(refusal()),
            },
        };
        let Some((paths, mutation_paths)) = paths_for_call(call) else {
            return Ok(());
        };
        // Filesystem check failures fail closed without exposing local paths.
        let allowed = self
            .blocking_call(move || Ok(paths_are_within_root(&root, &paths, mutation_paths)))
            .await
            .unwrap_or(false);
        if allowed { Ok(()) } else { Err(refusal()) }
    }
}

fn is_file_tool(name: &str) -> bool {
    matches!(
        name,
        "project.read_file"
            | "project.grep"
            | "project.glob"
            | "project.list_dir"
            | "project.write_file"
            | "project.edit"
            | "project.apply_patch"
    )
}

fn paths_for_call(call: &ToolCall) -> Option<(Vec<String>, bool)> {
    match call.name() {
        "project.read_file" | "project.write_file" | "project.edit" => call
            .arguments()
            .get("path")
            .and_then(serde_json::Value::as_str)
            .map(|path| (vec![path.to_owned()], true)),
        "project.apply_patch" => call
            .arguments()
            .get("patch")
            .and_then(serde_json::Value::as_str)
            .and_then(project_apply_patch::patch_target_paths)
            .map(|paths| (paths, true)),
        "project.grep" | "project.glob" | "project.list_dir" => Some((
            vec![
                call.arguments()
                    .get("path")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
            ],
            false,
        )),
        _ => None,
    }
}

fn paths_are_within_root(root: &Path, paths: &[String], mutation_paths: bool) -> bool {
    let Ok(root) = fs::canonicalize(root) else {
        return false;
    };
    root.is_dir()
        && paths.iter().all(|path| {
            let requested = Path::new(path);
            if requested
                .components()
                .any(|component| component == Component::ParentDir)
            {
                return false;
            }
            let resolved = if mutation_paths {
                resolve_project_mutation_target(&root, path, false)
                    .ok()
                    .map(|target| target.absolute_path)
            } else {
                let candidate = if requested.is_absolute() {
                    requested.to_path_buf()
                } else {
                    root.join(requested)
                };
                fs::canonicalize(candidate).ok()
            };
            resolved.is_some_and(|path| path == root || path.starts_with(&root))
        })
}

pub(super) fn refusal() -> ToolOutcome {
    ToolOutcome::Denied {
        reason: REFUSAL.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    #[test]
    fn persisted_limit_defaults_off_and_loads_from_the_data_directory() {
        let scratch = tempfile::tempdir().unwrap();
        let artifact_root = scratch.path().join("artifacts");
        fs::create_dir(&artifact_root).unwrap();
        assert!(!load_limit_preference(&artifact_root));
        fs::write(
            scratch.path().join("preferences.json"),
            r#"{"limit_file_tools_to_project":true}"#,
        )
        .unwrap();
        assert!(load_limit_preference(&artifact_root));
    }

    #[test]
    fn enabled_limit_allows_project_paths_and_rejects_traversal_and_symlink_escapes() {
        let scratch = tempfile::tempdir().unwrap();
        let root = scratch.path().join("project");
        fs::create_dir(&root).unwrap();
        fs::write(root.join("inside.txt"), "inside").unwrap();
        let outside = scratch.path().join("outside.txt");
        fs::write(&outside, "outside").unwrap();
        symlink(&outside, root.join("outside-link.txt")).unwrap();

        assert!(paths_are_within_root(&root, &["inside.txt".into()], true));
        assert!(!paths_are_within_root(
            &root,
            &["inside.txt/../inside.txt".into()],
            true
        ));
        assert!(!paths_are_within_root(
            &root,
            &[outside.to_string_lossy().into_owned()],
            true
        ));
        assert!(!paths_are_within_root(
            &root,
            &["outside-link.txt".into()],
            true
        ));
        assert!(!paths_are_within_root(
            &root,
            &["../outside.txt".into()],
            false
        ));
    }
}
