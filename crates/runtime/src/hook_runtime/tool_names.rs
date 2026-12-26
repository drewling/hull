//! Tool hooks see Claude Code's tool and argument names, so hooks written for it work unchanged.

use hull_core::{ProjectFolders, ToolCall};
use serde_json::{Value, json};
use std::path::Path;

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
/// start.
fn absolute(path: &str, folder: &Path, folders: &ProjectFolders) -> String {
    let path = Path::new(path);
    let joined = if folders.is_multiple() && folders.named(path).is_some() {
        folders.resolve(folders.root(), path)
    } else {
        folder.join(path)
    };
    // Collecting the components drops any `./`.
    joined
        .components()
        .collect::<std::path::PathBuf>()
        .display()
        .to_string()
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
                        Some(content) => {
                            ("Write", json!({"file_path": file_path, "content": content}))
                        }
                        None => ("Edit", json!({"file_path": file_path, "patch": patch})),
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
