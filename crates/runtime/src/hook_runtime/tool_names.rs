//! Tool hooks see Claude Code's tool and argument names, so hooks written for it work unchanged.

use crate::project_apply_patch::PatchedFile;
use hull_core::{ProjectFolders, ToolCall};
use serde_json::{Value, json};
use std::path::{Component, Path, PathBuf};

/// A call as a tool hook sees it. A patch is one of these per file.
pub(super) struct HookTool {
    /// Sent as `tool_name`: Claude Code's name, or Hull's where Claude Code has no such tool.
    pub(super) name: String,
    pub(super) input: Value,
}

/// Claude Code's name for a Hull tool, and the argument the two name differently.
fn standard(call: &ToolCall) -> (&str, Option<(&'static str, &'static str)>) {
    const PATH: Option<(&str, &str)> = Some(("path", "file_path"));
    match call.name() {
        "shell" if call.arguments().get("command").is_some() => ("Bash", None),
        "project.read_file" => ("Read", PATH),
        "project.write_file" => ("Write", PATH),
        "project.edit" => ("Edit", PATH),
        "project.glob" => ("Glob", None),
        "project.grep" => ("Grep", None),
        "project.create_seat" => ("Agent", Some(("instructions", "prompt"))),
        "web_fetch" => ("WebFetch", None),
        "web_search" => ("WebSearch", None),
        "skill" => ("Skill", Some(("name", "skill"))),
        name => (name, None),
    }
}

/// Claude Code always sends an absolute `file_path`; `folder` is where the call's relative paths
/// start. It names the file the writer would change, so an `if` rule cannot be stepped around
/// with `~`, `..` or a link.
fn absolute(path: &str, folder: &Path, folders: &ProjectFolders) -> String {
    let path = Path::new(path);
    let home = path.strip_prefix("~").ok().zip(std::env::home_dir());
    let joined = if let Some((rest, home)) = home {
        home.join(rest)
    } else if folders.is_multiple() && folders.named(path).is_some() {
        folders.resolve(folders.root(), path)
    } else {
        folder.join(path)
    };
    let mut resolved = PathBuf::new();
    // Component by component, so `..` leaves the folder a link leads to, as the kernel does.
    // What does not exist yet keeps its name.
    for component in joined.components() {
        if component == Component::ParentDir {
            resolved.pop();
        } else {
            resolved.push(component);
        }
        if let Ok(real) = std::fs::canonicalize(&resolved) {
            resolved = real;
        }
    }
    resolved.display().to_string()
}

pub(super) fn hook_tools(
    call: &ToolCall,
    folder: &Path,
    folders: &ProjectFolders,
) -> Vec<HookTool> {
    if call.name() == "project.apply_patch"
        && let Some(patch) = call.arguments().get("patch").and_then(Value::as_str)
    {
        let files = crate::project_apply_patch::patch_files(patch);
        if !files.is_empty() {
            return files
                .into_iter()
                .map(|(path, content)| {
                    let file_path = absolute(&path, folder, folders);
                    let (name, input) = match content {
                        PatchedFile::Added(content) => {
                            ("Write", json!({"file_path": file_path, "content": content}))
                        }
                        PatchedFile::Updated { old, new } => (
                            "Edit",
                            json!({"file_path": file_path, "old_string": old, "new_string": new, "patch": patch}),
                        ),
                        PatchedFile::Deleted => {
                            ("Edit", json!({"file_path": file_path, "patch": patch}))
                        }
                    };
                    HookTool {
                        name: name.into(),
                        input,
                    }
                })
                .collect();
        }
    }
    let (name, renamed) = standard(call);
    let mut input = call.arguments().clone();
    if let Some((hull, claude)) = renamed
        && let Some(object) = input.as_object_mut()
        && let Some(mut value) = object.remove(hull)
    {
        if claude == "file_path"
            && let Some(path) = value.as_str()
        {
            value = absolute(path, folder, folders).into();
        }
        object.insert(claude.into(), value);
    }
    vec![HookTool {
        name: name.into(),
        input,
    }]
}

/// A hook's replacement for `shown`, back under Hull's argument names.
pub(super) fn hull_arguments(call: &ToolCall, shown: &Value, mut input: Value) -> Value {
    if let Some((hull, claude)) = standard(call).1
        && let Some(object) = input.as_object_mut()
        && let Some(mut value) = object.remove(claude)
    {
        // An untouched value goes back as the seat wrote it, so a relative path still matches
        // the read its edit depends on.
        if shown.get(claude) == Some(&value)
            && let Some(written) = call.arguments().get(hull)
        {
            value = written.clone();
        }
        object.insert(hull.into(), value);
    }
    input
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_patched_update_shows_its_old_and_new_lines() {
        let patch = "*** Begin Patch\n*** Update File: a.rs\n@@\n keep\n-old\n+new\n*** End Patch";
        let call = ToolCall::new(
            hull_core::ToolCallId::new(),
            "project.apply_patch",
            json!({ "patch": patch }),
        )
        .unwrap();
        let folders = ProjectFolders::new("/repo".into(), Vec::new());
        let tools = hook_tools(&call, Path::new("/repo"), &folders);
        assert_eq!(tools[0].input["old_string"], "keep\nold\n");
        assert_eq!(tools[0].input["new_string"], "keep\nnew\n");
    }

    #[cfg(unix)]
    #[test]
    fn a_file_path_names_the_file_the_writer_changes() {
        let root = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(root.path()).unwrap();
        std::fs::create_dir_all(root.join("a/deep")).unwrap();
        std::os::unix::fs::symlink(root.join("a/deep"), root.join("link")).unwrap();
        let folders = ProjectFolders::new(root.clone(), Vec::new());
        let path = |path: &str| absolute(path, &root, &folders);

        assert_eq!(
            path("new/./../.env"),
            root.join(".env").display().to_string()
        );
        assert_eq!(path("link/../b"), root.join("a/b").display().to_string());
        let home = std::env::home_dir().unwrap();
        assert_eq!(
            path("~/missing-file"),
            std::fs::canonicalize(home)
                .unwrap()
                .join("missing-file")
                .display()
                .to_string()
        );
    }
}
