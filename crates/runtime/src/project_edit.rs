use crate::project_mutation::ProjectMutationWriteError;
use crate::{ProjectMutationContext, Runtime, RuntimeError};
use hull_core::{
    ContentBlock, ContentHash, ProjectId, ProjectRelativePath, RunContext, RunId, SeatId, ToolCall,
    ToolOutcome,
};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, VecDeque},
    fs::File,
    io::{Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
};
use tokio_util::sync::CancellationToken;

const MAX_READ_LEDGER_ENTRIES: usize = 4096;
type ReadReceiptKey = (ProjectId, SeatId, RunId, u64, String);

#[cfg(test)]
#[path = "project_edit_read_pages_tests.rs"]
mod read_pages_tests;

#[derive(Default)]
pub(super) struct ReadLedger {
    receipts: HashMap<ReadReceiptKey, ContentHash>,
    insertion_order: VecDeque<ReadReceiptKey>,
}

impl ReadLedger {
    fn record(
        &mut self,
        project: ProjectId,
        seat: SeatId,
        run: RunId,
        tool_round: u64,
        path: &str,
        hash: ContentHash,
    ) {
        let key = (project, seat, run, tool_round, path.to_owned());
        if let Some(index) = self.insertion_order.iter().position(|saved| saved == &key) {
            self.insertion_order.remove(index);
        }
        self.receipts.insert(key.clone(), hash);
        self.insertion_order.push_back(key);
        while self.receipts.len() > MAX_READ_LEDGER_ENTRIES {
            let Some(oldest) = self.insertion_order.pop_front() else {
                break;
            };
            self.receipts.remove(&oldest);
        }
    }

    fn take_for_edit(
        &mut self,
        project: ProjectId,
        seat: SeatId,
        run: RunId,
        edit_round: u64,
        path: &str,
    ) -> Option<ContentHash> {
        let preceding_round = edit_round.checked_sub(1).filter(|round| *round > 0);
        let eligible_key =
            preceding_round.map(|round| (project, seat, run, round, path.to_owned()));
        let eligible = eligible_key
            .as_ref()
            .and_then(|key| self.receipts.remove(key));
        self.remove_path_receipts(project, seat, run, path);
        eligible
    }

    fn remove_path_receipts(&mut self, project: ProjectId, seat: SeatId, run: RunId, path: &str) {
        self.receipts
            .retain(|(saved_project, saved_seat, saved_run, _, saved_path), _| {
                !(*saved_project == project
                    && *saved_seat == seat
                    && *saved_run == run
                    && saved_path == path)
            });
        self.insertion_order
            .retain(|key| !(key.0 == project && key.1 == seat && key.2 == run && key.4 == path));
    }
}

pub(super) fn record_read(
    runtime: &Runtime,
    project: ProjectId,
    seat: SeatId,
    run: RunId,
    tool_round: u64,
    path: &ProjectRelativePath,
    hash: ContentHash,
) {
    runtime
        .inner
        .project_file_reads
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .record(project, seat, run, tool_round, path.as_str(), hash);
}

pub(super) fn take_read_hash(
    runtime: &Runtime,
    project: ProjectId,
    seat: SeatId,
    run: RunId,
    edit_round: u64,
    path: &str,
) -> Option<ContentHash> {
    runtime
        .inner
        .project_file_reads
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .take_for_edit(project, seat, run, edit_round, path)
}

pub(super) fn invalidate_read(
    runtime: &Runtime,
    project: ProjectId,
    seat: SeatId,
    run: RunId,
    path: &str,
) {
    runtime
        .inner
        .project_file_reads
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .remove_path_receipts(project, seat, run, path);
}

#[allow(
    clippy::too_many_lines,
    reason = "Read-receipt validation, stale-content detection, and staged mutation are one edit transaction."
)]
pub(super) async fn edit(
    runtime: &Runtime,
    project: ProjectId,
    root: PathBuf,
    run: &RunContext,
    mutation: &ProjectMutationContext,
    call: &ToolCall,
    cancellation: CancellationToken,
) -> ToolOutcome {
    if cancellation.is_cancelled() {
        return ToolOutcome::Unknown {
            reason: "edit was admitted but did not start".into(),
        };
    }
    if run.scope.project() != project {
        return ToolOutcome::Denied {
            reason: "project edit is outside the authorized project".into(),
        };
    }
    let Ok(path) = ProjectRelativePath::new(
        call.arguments()["path"]
            .as_str()
            .unwrap_or_default()
            .to_owned(),
    ) else {
        return error("invalid_path", "project-relative path is invalid");
    };
    let old_string = call.arguments()["old_string"].as_str().unwrap_or_default();
    let new_string = call.arguments()["new_string"].as_str().unwrap_or_default();
    let replace_all = call.arguments()["replace_all"].as_bool().unwrap_or(false);
    if old_string.is_empty() {
        return error("invalid_edit", "old_string must be non-empty");
    }

    let Some(read_hash) = take_read_hash(
        runtime,
        project,
        run.owner,
        run.run,
        mutation.tool_round,
        path.as_str(),
    ) else {
        return error("read_required", "read the project file before editing it");
    };
    let root_for_read = root.clone();
    let path_for_read = path.clone();
    let old_for_read = old_string.to_owned();
    let new_for_read = new_string.to_owned();
    let cancellation_for_read = cancellation.clone();
    let prepared = tokio::task::spawn_blocking(move || {
        prepare_edit(
            &root_for_read,
            &path_for_read,
            &old_for_read,
            &new_for_read,
            replace_all,
            &cancellation_for_read,
        )
    })
    .await;
    let (current_hash, edit_result) = match prepared {
        Ok(Ok(result)) => result,
        Ok(Err(PrepareEditError::Cancelled)) => {
            return ToolOutcome::Unknown {
                reason: "project edit was cancelled before installation".into(),
            };
        }
        Ok(Err(_)) | Err(_) => {
            return error(
                "edit_read_failed",
                "project file could not be read for editing",
            );
        }
    };
    if current_hash != read_hash {
        invalidate_read(runtime, project, run.owner, run.run, path.as_str());
        return error(
            "file_changed",
            "project file changed since it was read; read it again",
        );
    }
    let Some((updated, count)) = edit_result else {
        return error(
            "edit_match_failed",
            "old_string must match the file exactly once unless replace_all is true",
        );
    };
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
        Ok(Some(result)) => {
            invalidate_read(runtime, project, run.owner, run.run, path.as_str());
            ToolOutcome::Success {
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
            }
        }
        Ok(None) => {
            invalidate_read(runtime, project, run.owner, run.run, path.as_str());
            error(
                "edit_conflict",
                "project file changed before the edit could be installed",
            )
        }
        Err(ProjectMutationWriteError::Runtime(RuntimeError::Provider(
            hull_providers::ProviderError::Cancelled,
        ))) => ToolOutcome::Unknown {
            reason: "edit was admitted but did not start".into(),
        },
        Err(ProjectMutationWriteError::Runtime(RuntimeError::EffectOutcomeUncertain)) => {
            ToolOutcome::Unknown {
                reason: "project edit may have been installed; read the file before retrying"
                    .into(),
            }
        }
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

pub(super) use crate::tools::tool_error as error;

enum ReplaceOutputError {
    Io,
}

enum PrepareEditError {
    Io,
    Cancelled,
}

fn prepare_edit(
    root: &Path,
    path: &hull_core::ProjectRelativePath,
    old: &str,
    new: &str,
    replace_all: bool,
    cancellation: &CancellationToken,
) -> Result<(ContentHash, Option<(File, usize)>), PrepareEditError> {
    if cancellation.is_cancelled() {
        return Err(PrepareEditError::Cancelled);
    }
    let file = crate::project_file_read::open_project_file(root, path)
        .map_err(|_| PrepareEditError::Io)?;
    let length = file.metadata().map_err(|_| PrepareEditError::Io)?.len();
    if length <= crate::MAX_PROJECT_FILE_BYTES as u64 {
        let current = crate::project_file_read::read_project_text(root, path)
            .map_err(|_| PrepareEditError::Io)?;
        let hash = ContentHash::sha256(current.as_bytes());
        let edited = replace_text_to_file(&current, old, new, replace_all)
            .map_err(|_| PrepareEditError::Io)?;
        return Ok((hash, edited));
    }
    stream_replace_to_file(file, old, new, replace_all, cancellation)
}

const EDIT_SCAN_CHUNK_BYTES: usize = 32 * 1024;

fn stream_replace_to_file(
    mut source: File,
    old: &str,
    new: &str,
    replace_all: bool,
    cancellation: &CancellationToken,
) -> Result<(ContentHash, Option<(File, usize)>), PrepareEditError> {
    let needle = old.as_bytes();
    let mut output = tempfile::tempfile().map_err(|_| PrepareEditError::Io)?;
    let mut output_len = 0;
    let mut digest = Sha256::new();
    let mut carry = Vec::new();
    let mut utf8_carry = Vec::new();
    let mut position = 0_u64;
    let mut emitted = 0_u64;
    let mut count = 0;
    let mut chunk = vec![0_u8; EDIT_SCAN_CHUNK_BYTES];

    loop {
        if cancellation.is_cancelled() {
            return Err(PrepareEditError::Cancelled);
        }
        let read = source.read(&mut chunk).map_err(|_| PrepareEditError::Io)?;
        let end_of_file = read == 0;
        let fresh = &chunk[..read];
        digest.update(fresh);
        validate_utf8_chunk(&mut utf8_carry, fresh)?;

        let base = position.saturating_sub(carry.len() as u64);
        carry.extend_from_slice(fresh);
        let stable_end = if end_of_file {
            carry.len()
        } else {
            carry.len().saturating_sub(needle.len().saturating_sub(1))
        };
        let mut search_from = 0;
        while needle.len() <= carry.len() {
            let Some(relative) = carry[search_from..]
                .windows(needle.len())
                .position(|window| window == needle)
            else {
                break;
            };
            let start = search_from + relative;
            if start >= stable_end {
                break;
            }
            let absolute_start = base + start as u64;
            if absolute_start < emitted {
                search_from = start.saturating_add(needle.len());
                continue;
            }
            write_source_range(
                &mut output,
                &mut output_len,
                &carry,
                base,
                emitted,
                absolute_start,
            )?;
            write_edit_part(&mut output, &mut output_len, new.as_bytes())
                .map_err(|_| PrepareEditError::Io)?;
            count += 1;
            emitted = absolute_start + needle.len() as u64;
            search_from = start.saturating_add(needle.len());
        }

        let stable_absolute = base + stable_end as u64;
        if stable_absolute > emitted {
            write_source_range(
                &mut output,
                &mut output_len,
                &carry,
                base,
                emitted,
                stable_absolute,
            )?;
            emitted = stable_absolute;
        }
        position += read as u64;
        if end_of_file {
            if !utf8_carry.is_empty() {
                return Err(PrepareEditError::Io);
            }
            break;
        }
        carry.drain(..stable_end);
    }

    let mut hash = String::with_capacity(64);
    for byte in digest.finalize() {
        hash.push(char::from(b"0123456789abcdef"[usize::from(byte >> 4)]));
        hash.push(char::from(b"0123456789abcdef"[usize::from(byte & 15)]));
    }
    let hash = ContentHash::new(hash).map_err(|_| PrepareEditError::Io)?;
    let edited = if count == 0 || (!replace_all && count != 1) {
        None
    } else {
        output
            .seek(SeekFrom::Start(0))
            .map_err(|_| PrepareEditError::Io)?;
        Some((output, count))
    };
    Ok((hash, edited))
}

fn validate_utf8_chunk(carry: &mut Vec<u8>, fresh: &[u8]) -> Result<(), PrepareEditError> {
    carry.extend_from_slice(fresh);
    match std::str::from_utf8(carry) {
        Ok(_) => carry.clear(),
        Err(error) if error.error_len().is_none() => {
            carry.drain(..error.valid_up_to());
        }
        Err(_) => return Err(PrepareEditError::Io),
    }
    Ok(())
}

fn write_source_range(
    output: &mut File,
    output_len: &mut usize,
    source: &[u8],
    base: u64,
    start: u64,
    end: u64,
) -> Result<(), PrepareEditError> {
    let start = usize::try_from(start.checked_sub(base).ok_or(PrepareEditError::Io)?)
        .map_err(|_| PrepareEditError::Io)?;
    let end = usize::try_from(end.checked_sub(base).ok_or(PrepareEditError::Io)?)
        .map_err(|_| PrepareEditError::Io)?;
    write_edit_part(output, output_len, &source[start..end]).map_err(|_| PrepareEditError::Io)
}

fn replace_text_to_file(
    source: &str,
    old: &str,
    new: &str,
    replace_all: bool,
) -> Result<Option<(File, usize)>, ReplaceOutputError> {
    if old.is_empty() {
        return Ok(None);
    }
    let exact: Vec<_> = source
        .match_indices(old)
        .map(|(at, _)| at..at + old.len())
        .collect();
    let (normalized_source, source_map) = normalize_with_offsets(source);
    let normalized_old = normalize_with_offsets(old).0;
    if normalized_old.is_empty() {
        return Ok(None);
    }
    let normalized_matches: Vec<_> = normalized_source
        .match_indices(&normalized_old)
        .map(|(at, _)| source_map[at]..source_map[at + normalized_old.len()])
        .collect();
    let matches = if exact.is_empty() {
        normalized_matches
    } else {
        // Exact matches take precedence, but a looser normalized match elsewhere
        // would make the user's intended target ambiguous.
        if normalized_matches.len() > exact.len() {
            return Ok(None);
        }
        exact
    };
    if matches.is_empty() || (!replace_all && matches.len() != 1) {
        return Ok(None);
    }
    let count = matches.len();
    let normalized_replacement = new.replace("\r\n", "\n").replace('\r', "\n");
    let mut output = tempfile::tempfile().map_err(|_| ReplaceOutputError::Io)?;
    let mut output_len = 0;
    let mut source_cursor = 0;
    for range in matches {
        write_edit_part(
            &mut output,
            &mut output_len,
            &source.as_bytes()[source_cursor..range.start],
        )?;
        let mut replacement =
            adapt_line_endings(&normalized_replacement, &source[range.clone()], source);
        if range.end < source.len()
            && replacement.ends_with("\r\n")
            && source[range.end..].starts_with("\r\n")
        {
            replacement.truncate(replacement.len() - 2);
        } else if range.end < source.len()
            && replacement.ends_with('\n')
            && source[range.end..].starts_with('\n')
        {
            replacement.pop();
        }
        write_edit_part(&mut output, &mut output_len, replacement.as_bytes())?;
        source_cursor = range.end;
    }
    write_edit_part(
        &mut output,
        &mut output_len,
        &source.as_bytes()[source_cursor..],
    )?;
    output
        .seek(SeekFrom::Start(0))
        .map_err(|_| ReplaceOutputError::Io)?;
    Ok(Some((output, count)))
}

fn write_edit_part(
    output: &mut File,
    output_len: &mut usize,
    bytes: &[u8],
) -> Result<(), ReplaceOutputError> {
    let next_len = output_len
        .checked_add(bytes.len())
        .ok_or(ReplaceOutputError::Io)?;
    output
        .write_all(bytes)
        .map_err(|_| ReplaceOutputError::Io)?;
    *output_len = next_len;
    Ok(())
}

fn normalize_with_offsets(source: &str) -> (String, Vec<usize>) {
    let bytes = source.as_bytes();
    let mut normalized = String::with_capacity(source.len());
    let mut source_offsets = vec![0];
    let mut cursor = 0;
    while cursor < bytes.len() {
        let line_end = bytes[cursor..]
            .iter()
            .position(|byte| matches!(byte, b'\r' | b'\n'))
            .map_or(bytes.len(), |offset| cursor + offset);
        let body = &source[cursor..line_end];
        let kept = body.trim_end_matches(char::is_whitespace).len();
        normalized.push_str(&body[..kept]);
        source_offsets.extend(cursor + 1..=cursor + kept);
        if line_end == bytes.len() {
            cursor = line_end;
            continue;
        }
        let newline_end = if bytes[line_end] == b'\r' && bytes.get(line_end + 1) == Some(&b'\n') {
            line_end + 2
        } else {
            line_end + 1
        };
        normalized.push('\n');
        source_offsets.push(newline_end);
        cursor = newline_end;
    }
    (normalized, source_offsets)
}

fn adapt_line_endings(replacement: &str, matched: &str, source: &str) -> String {
    let crlf = matched.matches("\r\n").count();
    let lf = matched.matches('\n').count().saturating_sub(crlf);
    let cr = matched.matches('\r').count().saturating_sub(crlf);
    let (crlf, lf, cr) = if crlf + lf + cr == 0 {
        let crlf = source.matches("\r\n").count();
        (
            crlf,
            source.matches('\n').count().saturating_sub(crlf),
            source.matches('\r').count().saturating_sub(crlf),
        )
    } else {
        (crlf, lf, cr)
    };
    if crlf >= lf && crlf >= cr && crlf > 0 {
        replacement.replace('\n', "\r\n")
    } else if cr > lf && cr > 0 {
        replacement.replace('\n', "\r")
    } else {
        replacement.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::{ReadLedger, replace_text_to_file};
    use hull_core::{ContentHash, ProjectId, RunId, SeatId};
    use std::io::Read;

    fn replace_text(
        source: &str,
        old: &str,
        new: &str,
        replace_all: bool,
    ) -> Option<(String, usize)> {
        let (mut output, count) = replace_text_to_file(source, old, new, replace_all).ok()??;
        let mut edited = String::new();
        output.read_to_string(&mut edited).ok()?;
        Some((edited, count))
    }

    #[test]
    fn edit_receipt_is_one_shot_and_scoped_to_the_immediately_following_round_and_run() {
        let project = ProjectId::new();
        let seat = SeatId::new();
        let run = RunId::new();
        let other_run = RunId::new();
        let hash = ContentHash::sha256(b"content");
        let mut ledger = ReadLedger::default();
        ledger.record(project, seat, run, 1, "src/lib.rs", hash.clone());

        assert!(
            ledger
                .take_for_edit(project, seat, other_run, 2, "src/lib.rs")
                .is_none()
        );
        assert_eq!(
            ledger.take_for_edit(project, seat, run, 2, "src/lib.rs"),
            Some(hash)
        );
        assert!(
            ledger
                .take_for_edit(project, seat, run, 2, "src/lib.rs")
                .is_none()
        );
    }

    #[test]
    fn same_round_or_stale_read_receipt_is_consumed_and_cannot_authorize_a_later_edit() {
        let project = ProjectId::new();
        let seat = SeatId::new();
        let run = RunId::new();
        let mut ledger = ReadLedger::default();
        ledger.record(
            project,
            seat,
            run,
            1,
            "src/lib.rs",
            ContentHash::sha256(b"content"),
        );

        assert!(
            ledger
                .take_for_edit(project, seat, run, 1, "src/lib.rs")
                .is_none()
        );
        assert!(
            ledger
                .take_for_edit(project, seat, run, 2, "src/lib.rs")
                .is_none()
        );

        ledger.record(
            project,
            seat,
            run,
            3,
            "src/lib.rs",
            ContentHash::sha256(b"content"),
        );
        assert!(
            ledger
                .take_for_edit(project, seat, run, 5, "src/lib.rs")
                .is_none()
        );
        assert!(
            ledger
                .take_for_edit(project, seat, run, 4, "src/lib.rs")
                .is_none()
        );
    }

    #[test]
    fn no_runtime_read_receipt_means_external_reads_cannot_authorize_edit() {
        let mut ledger = ReadLedger::default();
        assert!(
            ledger
                .take_for_edit(
                    ProjectId::new(),
                    SeatId::new(),
                    RunId::new(),
                    2,
                    "src/lib.rs"
                )
                .is_none()
        );
    }

    #[test]
    fn exact_edit_requires_unique_match_unless_replace_all_is_enabled() {
        assert!(replace_text("one one", "one", "two", false).is_none());
        assert_eq!(
            replace_text("one one", "one", "two", true),
            Some(("two two".into(), 2))
        );
    }

    #[test]
    fn edit_falls_back_to_line_endings_and_trailing_whitespace_only() {
        let (edited, matches) = replace_text(
            "alpha  \r\nbeta\r\n",
            "alpha\nbeta\n",
            "gamma\ndelta\n",
            false,
        )
        .unwrap();
        assert_eq!(matches, 1);
        assert_eq!(edited, "gamma\r\ndelta\r\n");
    }

    #[test]
    fn replacement_normalizes_crlf_input_without_duplicating_carriage_returns() {
        let (edited, matches) = replace_text(
            "before\r\nafter\r\n",
            "before",
            "first\r\nsecond\r\n",
            false,
        )
        .unwrap();
        assert_eq!(matches, 1);
        assert_eq!(edited, "first\r\nsecond\r\nafter\r\n");
    }

    #[test]
    fn replacement_uses_the_matched_lines_local_line_ending() {
        let (edited, matches) =
            replace_text("alpha\r\nbeta\ngamma\r\n", "beta\n", "one\ntwo\n", false).unwrap();
        assert_eq!(matches, 1);
        assert_eq!(edited, "alpha\r\none\ntwo\ngamma\r\n");
    }

    #[test]
    fn normalized_ambiguous_edit_is_rejected() {
        assert!(replace_text("x  \ny  \nx\ny", "x\ny", "z", false).is_none());
    }

    #[test]
    fn replacement_output_can_exceed_one_mebibyte() {
        let replacement = "y".repeat(1024 * 1024 + 1);
        let (edited, count) = replace_text("x", "x", &replacement, false).unwrap();

        assert_eq!(count, 1);
        assert_eq!(edited.len(), replacement.len());
        assert!(edited.bytes().all(|byte| byte == b'y'));
    }
}
