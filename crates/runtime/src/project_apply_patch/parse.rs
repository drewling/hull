use super::{ADD, ApplyPatchError, BEGIN, DELETE, END, END_OF_FILE, UPDATE};
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) enum Operation {
    Add { path: String, lines: Vec<String> },
    Update { path: String, hunks: Vec<Hunk> },
    Delete { path: String },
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
    if lines.first().copied() != Some(BEGIN) {
        return Err(ApplyPatchError::InvalidPatch(
            "the first line must be exactly `*** Begin Patch`",
        ));
    }
    if lines.last().copied() != Some(END) {
        return Err(ApplyPatchError::InvalidPatch(
            "the last line must be exactly `*** End Patch`",
        ));
    }
    lines.remove(0);
    lines.pop();
    if lines.is_empty() {
        return Err(ApplyPatchError::InvalidPatch(
            "add at least one `*** Add File: path`, `*** Update File: path` or `*** Delete File: path`",
        ));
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
                    return Err(ApplyPatchError::InvalidPatch(
                        "every line of an added file must start with +, including blank lines",
                    ));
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
                    let hunk = current.as_mut().ok_or(ApplyPatchError::InvalidPatch(
                        "put an @@ line before the end-of-file marker",
                    ))?;
                    hunk.end_of_file = true;
                } else {
                    let hunk = current.as_mut().ok_or(ApplyPatchError::InvalidPatch(
                        "put an @@ line before the first changed line",
                    ))?;
                    let (prefix, body) = line
                        .split_at_checked(1)
                        .ok_or(ApplyPatchError::InvalidPatch("a blank line in a hunk still needs a prefix: a space for context, - to remove or + to add"))?;
                    match prefix {
                        " " => hunk.lines.push(HunkLine::Context(body.to_owned())),
                        "-" => hunk.lines.push(HunkLine::Remove(body.to_owned())),
                        "+" => hunk.lines.push(HunkLine::Add(body.to_owned())),
                        _ => {
                            return Err(ApplyPatchError::InvalidPatch(
                                "every hunk line must start with a space for context, - to remove or + to add",
                            ));
                        }
                    }
                }
                index += 1;
            }
            if let Some(hunk) = current {
                hunks.push(hunk);
            }
            if hunks.is_empty() {
                return Err(ApplyPatchError::InvalidPatch(
                    "an update needs a hunk: an @@ line, then the changed lines",
                ));
            }
            operations.push(Operation::Update { path, hunks });
        } else if let Some(path) = header.strip_prefix(DELETE) {
            let path = parse_path(path)?;
            if index < lines.len() && !is_operation_header(lines[index]) {
                return Err(ApplyPatchError::InvalidPatch(
                    "remove the lines under `*** Delete File: path`; a deletion has no body",
                ));
            }
            operations.push(Operation::Delete { path });
        } else {
            return Err(ApplyPatchError::InvalidPatch(
                "each operation must start with `*** Add File: path`, `*** Update File: path` or `*** Delete File: path`",
            ));
        }
    }
    Ok(operations)
}

pub(super) fn parse_path(raw: &str) -> Result<String, ApplyPatchError> {
    if raw.is_empty() || raw.as_bytes().contains(&0) {
        Err(ApplyPatchError::InvalidPath)
    } else {
        Ok(raw.to_owned())
    }
}

pub(super) fn is_operation_header(line: &str) -> bool {
    line.starts_with(ADD) || line.starts_with(UPDATE) || line.starts_with(DELETE)
}
