use super::{
    ApplyPatchError,
    parse::{Hunk, HunkLine, SourceLine},
};
use std::io::Write;

pub(super) fn write_hunks(
    source: &[u8],
    hunks: &[Hunk],
    writer: &mut impl Write,
) -> Result<(), ApplyPatchError> {
    let source = std::str::from_utf8(source).map_err(|_| ApplyPatchError::InvalidContext)?;
    let (mut lines, newline) = split_source_lines(source);
    let mut cursor = 0;

    for hunk in hunks {
        let old = hunk
            .lines
            .iter()
            .filter_map(|line| match line {
                HunkLine::Context(text) | HunkLine::Remove(text) => Some(text.as_str()),
                HunkLine::Add(_) => None,
            })
            .collect::<Vec<_>>();
        let section_start = if let Some(section) = &hunk.section {
            let sections: Vec<usize> = (cursor..lines.len())
                .filter(|index| lines[*index].text.contains(section))
                .collect();
            match sections.as_slice() {
                [index] => index + 1,
                _ => return Err(ApplyPatchError::InvalidContext),
            }
        } else {
            cursor
        };
        let starts: Vec<usize> = if old.is_empty() {
            vec![section_start.min(lines.len())]
        } else if old.len() > lines.len().saturating_sub(section_start) {
            Vec::new()
        } else {
            (section_start..=lines.len() - old.len())
                .filter(|start| {
                    lines[*start..*start + old.len()]
                        .iter()
                        .map(|line| line.text.as_str())
                        .eq(old.iter().copied())
                })
                .collect()
        };
        if starts.len() != 1 {
            return Err(ApplyPatchError::InvalidContext);
        }
        let start = starts[0];
        if hunk.end_of_file && start + old.len() != lines.len() {
            return Err(ApplyPatchError::InvalidContext);
        }
        let end = start + old.len();
        let mut replacement = Vec::new();
        let mut source_index = start;
        let mut removed_ending: Option<String> = None;
        for change in &hunk.lines {
            match change {
                HunkLine::Context(_) => {
                    replacement.push(lines[source_index].clone());
                    source_index += 1;
                    removed_ending = None;
                }
                HunkLine::Remove(_) => {
                    removed_ending = Some(lines[source_index].ending.clone());
                    source_index += 1;
                }
                HunkLine::Add(text) => {
                    let ending = removed_ending.clone().unwrap_or_else(|| {
                        replacement
                            .last()
                            .map(|line: &SourceLine| line.ending.clone())
                            .filter(|ending| !ending.is_empty())
                            .or_else(|| {
                                lines
                                    .get(source_index)
                                    .map(|line| line.ending.clone())
                                    .filter(|ending| !ending.is_empty())
                            })
                            .unwrap_or_else(|| newline.to_owned())
                    });
                    replacement.push(SourceLine {
                        text: text.clone(),
                        ending,
                    });
                }
            }
        }
        if old.is_empty()
            && start == lines.len()
            && let Some(previous) = lines.last_mut().filter(|line| line.ending.is_empty())
        {
            newline.clone_into(&mut previous.ending);
        }
        lines.splice(start..end, replacement);
        cursor = start
            + hunk
                .lines
                .iter()
                .filter(|line| !matches!(line, HunkLine::Remove(_)))
                .count();
    }

    for line in lines {
        write_patch_bytes(writer, line.text.as_bytes())?;
        write_patch_bytes(writer, line.ending.as_bytes())?;
    }
    Ok(())
}

pub(super) fn write_added_lines(
    lines: &[String],
    writer: &mut impl Write,
) -> Result<(), ApplyPatchError> {
    for (index, line) in lines.iter().enumerate() {
        if index > 0 {
            write_patch_bytes(writer, b"\n")?;
        }
        write_patch_bytes(writer, line.as_bytes())?;
    }
    if !lines.is_empty() {
        write_patch_bytes(writer, b"\n")?;
    }
    Ok(())
}

pub(super) fn write_patch_bytes(
    writer: &mut impl Write,
    bytes: &[u8],
) -> Result<(), ApplyPatchError> {
    writer
        .write_all(bytes)
        .map_err(|_| ApplyPatchError::FilesystemFailure)?;
    Ok(())
}

pub(super) fn split_source_lines(source: &str) -> (Vec<SourceLine>, &'static str) {
    let newline = if source.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    };
    let mut lines = Vec::new();
    for raw in source.split_inclusive('\n') {
        if let Some(text) = raw.strip_suffix("\r\n") {
            lines.push(SourceLine {
                text: text.to_owned(),
                ending: "\r\n".to_owned(),
            });
        } else if let Some(text) = raw.strip_suffix('\n') {
            lines.push(SourceLine {
                text: text.to_owned(),
                ending: "\n".to_owned(),
            });
        } else {
            lines.push(SourceLine {
                text: raw.to_owned(),
                ending: String::new(),
            });
        }
    }
    (lines, newline)
}
