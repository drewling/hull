use crate::project_mutation::ProjectMutationWriteError;
use crate::{MAX_PROJECT_FILE_BYTES, ProjectMutationContext, Runtime, RuntimeError};
use hull_core::{ContentBlock, ContentHash, ProjectRelativePath, SeatId, ToolCall, ToolOutcome};
use std::{
    io::{Cursor, Read},
    path::Path,
};
use tokio_util::sync::CancellationToken;

pub(super) fn record_read(
    runtime: &Runtime,
    seat: SeatId,
    root: &Path,
    path: &ProjectRelativePath,
    hash: ContentHash,
) {
    runtime
        .inner
        .project_file_reads
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .insert((seat, root.join(path.as_str())), hash);
}

pub(super) fn read_hash(
    runtime: &Runtime,
    seat: SeatId,
    root: &Path,
    path: &str,
) -> Option<ContentHash> {
    runtime
        .inner
        .project_file_reads
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .get(&(seat, root.join(path)))
        .cloned()
}

pub(super) fn invalidate_read(runtime: &Runtime, seat: SeatId, root: &Path, path: &str) {
    runtime
        .inner
        .project_file_reads
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .remove(&(seat, root.join(path)));
}

pub(super) async fn edit(
    runtime: &Runtime,
    root: std::path::PathBuf,
    mutation: &ProjectMutationContext,
    call: &ToolCall,
    cancellation: CancellationToken,
) -> ToolOutcome {
    if cancellation.is_cancelled() {
        return error("outcome_unknown", "edit was admitted but did not start");
    }
    let Some(project) = mutation.run.project() else {
        return super::tools::no_project();
    };
    let Ok(path) = ProjectRelativePath::new(call.arguments()["path"].as_str().unwrap_or_default())
    else {
        return error("invalid_path", "project-relative path is invalid");
    };
    let Some(expected_hash) = read_hash(runtime, mutation.run.owner, &root, path.as_str()) else {
        return error("read_required", "read the project file before editing it");
    };
    let old_string = call.arguments()["old_string"].as_str().unwrap_or_default();
    let new_string = call.arguments()["new_string"].as_str().unwrap_or_default();
    let replace_all = call.arguments()["replace_all"].as_bool().unwrap_or(false);
    let read_root = root.clone();
    let read_path = path.clone();
    let current =
        match tokio::task::spawn_blocking(move || read_for_edit(&read_root, &read_path)).await {
            Ok(Ok(current)) => current,
            Ok(Err(outcome)) => return outcome,
            Err(_) => {
                return error(
                    "edit_read_failed",
                    "project file could not be read for editing",
                );
            }
        };
    let current_hash = ContentHash::sha256(current.as_bytes());
    if current_hash != expected_hash {
        return error(
            "file_changed",
            "file changed since you read it; read it again",
        );
    }
    let Some((updated, count)) = replace_text(&current, old_string, new_string, replace_all) else {
        return error(
            "edit_match_failed",
            "old_string must match the file exactly once unless replace_all is true",
        );
    };
    let updated = Cursor::new(updated.into_bytes());
    match runtime
        .write_project_file_from_reader_for_turn(
            project,
            root,
            mutation,
            path.clone(),
            Some(current_hash),
            updated,
            cancellation,
        )
        .await
    {
        Ok(Some(result)) => ToolOutcome::Success {
            content: vec![ContentBlock::Text {
                text: if result.undo_unavailable {
                    format!(
                        "edited {path} ({count} match{}); undo is unavailable for this tool round because a complete before-image was not retained",
                        if count == 1 { "" } else { "es" }
                    )
                } else {
                    format!(
                        "edited {path} ({count} match{})",
                        if count == 1 { "" } else { "es" }
                    )
                },
            }],
        },
        Ok(None) => error(
            "file_changed",
            "file changed since you read it; read it again",
        ),
        Err(ProjectMutationWriteError::Runtime(RuntimeError::Provider(
            hull_providers::ProviderError::Cancelled,
        ))) => ToolOutcome::Cancelled,
        Err(ProjectMutationWriteError::InvalidPath) => {
            error("edit_failed", "project edit target is no longer valid")
        }
        Err(ProjectMutationWriteError::Io) => {
            error("edit_failed", "edited project file could not be installed")
        }
        Err(ProjectMutationWriteError::Runtime(_)) => {
            error("edit_failed", "project edit could not be installed")
        }
    }
}

fn read_for_edit(root: &Path, path: &ProjectRelativePath) -> Result<String, ToolOutcome> {
    let file = crate::project_file_read::open_project_file(root, path).map_err(|_| {
        error(
            "edit_read_failed",
            "project file could not be read for editing",
        )
    })?;
    let mut bytes = Vec::new();
    file.take(MAX_PROJECT_FILE_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| {
            error(
                "edit_read_failed",
                "project file could not be read for editing",
            )
        })?;
    if bytes.len() > MAX_PROJECT_FILE_BYTES {
        return Err(error(
            "edit_too_large",
            "project.edit reads files up to 1 MiB; use a bounded patch or shell for larger files",
        ));
    }
    String::from_utf8(bytes)
        .map_err(|_| error("edit_read_failed", "project file is not UTF-8 text"))
}

pub(super) use crate::tools::tool_error as error;

fn replace_text(source: &str, old: &str, new: &str, replace_all: bool) -> Option<(String, usize)> {
    if old.is_empty() {
        return None;
    }
    let mut matches: Vec<_> = source
        .match_indices(old)
        .map(|(start, text)| start..start + text.len())
        .collect();
    if !matches.is_empty() && !replace_all && source.find(old) != source.rfind(old) {
        return None;
    }
    if matches.is_empty() {
        let (normalized, offsets) = normalize_with_offsets(source);
        let needle = normalize_with_offsets(old).0;
        if needle.is_empty() {
            return None;
        }
        if !replace_all && normalized.find(&needle) != normalized.rfind(&needle) {
            return None;
        }
        matches = normalized
            .match_indices(&needle)
            .map(|(start, text)| Some(*offsets.get(start)?..*offsets.get(start + text.len())?))
            .collect::<Option<Vec<_>>>()?;
    }
    if matches.is_empty() || (!replace_all && matches.len() != 1) {
        return None;
    }
    let replacement = dominant_line_ending(source, new);
    let count = matches.len();
    let mut output = String::new();
    let mut cursor = 0;
    for range in matches {
        output.push_str(source.get(cursor..range.start)?);
        output.push_str(&replacement);
        cursor = range.end;
    }
    output.push_str(source.get(cursor..)?);
    Some((output, count))
}

fn dominant_line_ending(source: &str, replacement: &str) -> String {
    let crlf = source.matches("\r\n").count();
    let lf = source.matches('\n').count() - crlf;
    let cr = source.matches('\r').count() - crlf;
    let ending = if crlf > 0 && crlf >= lf && crlf >= cr {
        "\r\n"
    } else if cr > lf {
        "\r"
    } else {
        "\n"
    };
    replacement
        .replace("\r\n", "\n")
        .replace('\r', "\n")
        .replace('\n', ending)
}

fn normalize_with_offsets(source: &str) -> (String, Vec<usize>) {
    let mut normalized = String::new();
    let mut offsets = vec![0];
    let mut characters = source.char_indices().peekable();
    while let Some((start, character)) = characters.next() {
        if matches!(character, '\r' | '\n') {
            let trimmed = normalized.trim_end_matches([' ', '\t']).len();
            normalized.truncate(trimmed);
            offsets.truncate(trimmed + 1);
            let mut end = start + character.len_utf8();
            if character == '\r' && characters.peek().is_some_and(|(_, next)| *next == '\n') {
                characters.next();
                end += 1;
            }
            normalized.push('\n');
            offsets.push(end);
        } else {
            normalized.push(character);
            offsets.extend(start + 1..=start + character.len_utf8());
        }
    }
    let trimmed = normalized.trim_end_matches([' ', '\t']).len();
    normalized.truncate(trimmed);
    offsets.truncate(trimmed + 1);
    (normalized, offsets)
}

#[cfg(test)]
mod tests;
