use super::{ADD, ApplyPatchError, BEGIN, DELETE, END, END_OF_FILE, UPDATE};
use hull_core::ProjectRelativePath;

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) enum Operation {
    Add {
        path: ProjectRelativePath,
        lines: Vec<String>,
    },
    Update {
        path: ProjectRelativePath,
        hunks: Vec<Hunk>,
    },
    Delete {
        path: ProjectRelativePath,
    },
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct Hunk {
    pub(super) section: Option<String>,
    pub(super) lines: Vec<HunkLine>,
    pub(super) end_of_file: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) enum HunkLine {
    Context(String),
    Remove(String),
    Add(String),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct SourceLine {
    pub(super) text: String,
    pub(super) ending: String,
}

pub(super) fn parse_patch(patch_text: &str) -> Result<Vec<Operation>, ApplyPatchError> {
    let mut lines: Vec<&str> = patch_text.lines().collect();
    if lines.first().copied() != Some(BEGIN) || lines.last().copied() != Some(END) {
        return Err(ApplyPatchError::InvalidPatch("missing patch boundary"));
    }
    lines.remove(0);
    lines.pop();
    if lines.is_empty() {
        return Err(ApplyPatchError::InvalidPatch("patch has no operations"));
    }

    let mut operations = Vec::new();
    let mut index = 0;
    while index < lines.len() {
        let header = lines[index];
        index += 1;
        if let Some(path) = header.strip_prefix(ADD) {
            let path = parse_path(path)?;
            let mut added = Vec::new();
            while index < lines.len() && !is_operation_header(lines[index]) {
                let Some(line) = lines[index].strip_prefix('+') else {
                    return Err(ApplyPatchError::InvalidPatch("add lines must begin with +"));
                };
                added.push(line.to_owned());
                index += 1;
            }
            operations.push(Operation::Add { path, lines: added });
        } else if let Some(path) = header.strip_prefix(UPDATE) {
            let path = parse_path(path)?;
            let mut hunks = Vec::new();
            let mut current: Option<Hunk> = None;
            while index < lines.len() && !is_operation_header(lines[index]) {
                let line = lines[index];
                if line == "@@" || line.starts_with("@@ ") {
                    if let Some(hunk) = current.take() {
                        hunks.push(hunk);
                    }
                    current = Some(Hunk {
                        section: line.strip_prefix("@@ ").map(str::to_owned),
                        lines: Vec::new(),
                        end_of_file: false,
                    });
                } else if line == END_OF_FILE {
                    let hunk = current
                        .as_mut()
                        .ok_or(ApplyPatchError::InvalidPatch("EOF marker outside a hunk"))?;
                    hunk.end_of_file = true;
                } else {
                    let hunk = current
                        .as_mut()
                        .ok_or(ApplyPatchError::InvalidPatch("change line outside a hunk"))?;
                    let (prefix, body) = line
                        .split_at_checked(1)
                        .ok_or(ApplyPatchError::InvalidPatch("empty change line"))?;
                    match prefix {
                        " " => hunk.lines.push(HunkLine::Context(body.to_owned())),
                        "-" => hunk.lines.push(HunkLine::Remove(body.to_owned())),
                        "+" => hunk.lines.push(HunkLine::Add(body.to_owned())),
                        _ => return Err(ApplyPatchError::InvalidPatch("unknown hunk line prefix")),
                    }
                }
                index += 1;
            }
            if let Some(hunk) = current {
                hunks.push(hunk);
            }
            if hunks.is_empty() {
                return Err(ApplyPatchError::InvalidPatch("update has no hunks"));
            }
            operations.push(Operation::Update { path, hunks });
        } else if let Some(path) = header.strip_prefix(DELETE) {
            let path = parse_path(path)?;
            if index < lines.len() && !is_operation_header(lines[index]) {
                return Err(ApplyPatchError::InvalidPatch("delete operation has a body"));
            }
            operations.push(Operation::Delete { path });
        } else {
            return Err(ApplyPatchError::InvalidPatch("unknown operation header"));
        }
    }
    Ok(operations)
}

pub(super) fn parse_path(raw: &str) -> Result<ProjectRelativePath, ApplyPatchError> {
    ProjectRelativePath::new(raw.to_owned()).map_err(|_| ApplyPatchError::InvalidPath)
}

pub(super) fn is_operation_header(line: &str) -> bool {
    line.starts_with(ADD) || line.starts_with(UPDATE) || line.starts_with(DELETE)
}
