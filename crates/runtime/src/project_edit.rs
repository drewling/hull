use crate::project_mutation::ProjectMutationWriteError;
use crate::{ProjectMutationContext, Runtime, RuntimeError};
use hull_core::{
    ContentBlock, ContentHash, ProjectId, RunContext, RunId, SeatId, ToolCall, ToolOutcome,
};
use hull_store::{ProjectMutationEntryIdentity, ProjectMutationTarget};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, VecDeque},
    fs::File,
    io::{Read, Seek, SeekFrom, Write},
    ops::Range,
    path::PathBuf,
};
use tokio_util::sync::CancellationToken;

const MAX_READ_LEDGER_ENTRIES: usize = 4096;
type ReadReceiptKey = (ProjectId, SeatId, RunId, u64, String);

#[derive(Default)]
pub(super) struct ReadLedger {
    receipts: HashMap<ReadReceiptKey, ReadReceipt>,
    insertion_order: VecDeque<ReadReceiptKey>,
}

#[derive(Debug, Eq, PartialEq)]
pub(super) struct ReadReceipt {
    pub(super) hash: ContentHash,
    pub(super) page_range: Option<Range<u64>>,
    pub(super) identity: ProjectMutationEntryIdentity,
}

impl ReadLedger {
    fn record(&mut self, key: ReadReceiptKey, receipt: ReadReceipt) {
        if let Some(index) = self.insertion_order.iter().position(|saved| saved == &key) {
            self.insertion_order.remove(index);
        }
        self.receipts.insert(key.clone(), receipt);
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
    ) -> Option<ReadReceipt> {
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
    path: &str,
    receipt: ReadReceipt,
) {
    let key = (project, seat, run, tool_round, path.to_owned());
    runtime
        .inner
        .project_file_reads
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .record(key, receipt);
}

pub(super) fn take_read_receipt(
    runtime: &Runtime,
    project: ProjectId,
    seat: SeatId,
    run: RunId,
    edit_round: u64,
    path: &str,
) -> Option<ReadReceipt> {
    runtime
        .inner
        .project_file_reads
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .take_for_edit(project, seat, run, edit_round, path)
}

pub(super) fn take_read_hash(
    runtime: &Runtime,
    project: ProjectId,
    seat: SeatId,
    run: RunId,
    edit_round: u64,
    path: &str,
) -> Option<ContentHash> {
    take_read_receipt(runtime, project, seat, run, edit_round, path)
        .filter(|receipt| receipt.page_range.is_none())
        .map(|receipt| receipt.hash)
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

#[expect(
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
        return ToolOutcome::Error {
            code: "outcome_unknown".into(),
            message: "edit was admitted but did not start".into(),
        };
    }
    if run.project() != Some(project) {
        return ToolOutcome::Denied {
            reason: "project edit is outside the authorized project".into(),
        };
    }
    let Some(raw_path) = call
        .arguments()
        .get("path")
        .and_then(serde_json::Value::as_str)
    else {
        return error("invalid_path", "file path must be text");
    };
    if raw_path.is_empty() || raw_path.as_bytes().contains(&0) {
        return error("invalid_path", "file path is invalid");
    }
    let raw_path = raw_path.to_owned();
    let old_string = call.arguments()["old_string"].as_str().unwrap_or_default();
    let new_string = call.arguments()["new_string"].as_str().unwrap_or_default();
    let replace_all = call.arguments()["replace_all"].as_bool().unwrap_or(false);
    if old_string.is_empty() {
        return error("invalid_edit", "old_string must be non-empty");
    }

    let Some(read_receipt) = take_read_receipt(
        runtime,
        project,
        run.owner,
        run.run,
        mutation.tool_round,
        &raw_path,
    ) else {
        return error("read_required", "read the project file before editing it");
    };
    let resolve_root = root.clone();
    let resolve_path = raw_path.clone();
    let target = match tokio::task::spawn_blocking(move || {
        crate::project_file_write::resolve_project_mutation_target(
            &resolve_root,
            &resolve_path,
            false,
        )
    })
    .await
    {
        Ok(Ok(target)) => target,
        _ => {
            invalidate_read(runtime, project, run.owner, run.run, &raw_path);
            return error(
                "edit_read_failed",
                "project file could not be resolved for editing",
            );
        }
    };
    if target.identity != read_receipt.identity {
        invalidate_read(runtime, project, run.owner, run.run, &raw_path);
        return error(
            "file_changed",
            "the path now resolves to a different file; read it again",
        );
    }

    let (updated, count, current_hash) = if let Some(page_range) = read_receipt.page_range {
        let offset = call
            .arguments()
            .get("offset")
            .and_then(serde_json::Value::as_u64);
        let version = call
            .arguments()
            .get("version")
            .and_then(serde_json::Value::as_str)
            .and_then(|value| ContentHash::new(value).ok());
        let Some(offset) = offset.filter(|offset| {
            *offset >= page_range.start
                && offset
                    .checked_add(old_string.len() as u64)
                    .is_some_and(|end| end <= page_range.end)
        }) else {
            return error(
                "invalid_edit",
                "offset and old_string must stay within the read page",
            );
        };
        if version.as_ref() != Some(&read_receipt.hash) {
            return error(
                "file_changed",
                "edit version must match the immediately preceding page read",
            );
        }
        if replace_all {
            return error(
                "invalid_edit",
                "page-based edits replace one exact match at offset",
            );
        }
        let expected_hash = read_receipt.hash;
        let expected_hash_for_edit = expected_hash.clone();
        let target_for_edit = target.clone();
        let old_for_edit = old_string.to_owned();
        let new_for_edit = new_string.to_owned();
        let page_cancellation = cancellation.clone();
        let prepared = tokio::task::spawn_blocking(move || {
            replace_page_to_file(
                &target_for_edit,
                offset,
                &old_for_edit,
                &new_for_edit,
                &expected_hash_for_edit,
                &page_cancellation,
            )
        })
        .await;
        let prepared = match prepared {
            Ok(Ok(Some(result))) => result,
            Ok(Ok(None) | Err(PageEditError::MatchFailed)) => {
                return error("edit_match_failed", "old_string does not match at offset");
            }
            Ok(Err(PageEditError::Changed)) => {
                invalidate_read(runtime, project, run.owner, run.run, &raw_path);
                return error(
                    "file_changed",
                    "project file changed since the page was read",
                );
            }
            Ok(Err(PageEditError::Cancelled)) => {
                return ToolOutcome::Error {
                    code: "outcome_unknown".into(),
                    message: "edit was admitted but did not start".into(),
                };
            }
            Ok(Err(PageEditError::Io)) | Err(_) => {
                return error("edit_failed", "edited project file could not be prepared");
            }
        };
        (prepared.0, prepared.1, expected_hash)
    } else {
        if call.arguments().get("offset").is_some() || call.arguments().get("version").is_some() {
            return error(
                "invalid_edit",
                "offset and version require a preceding paged read",
            );
        }
        let path_for_read = target.absolute_path.clone();
        let Ok(Ok(current)) = tokio::task::spawn_blocking(move || {
            crate::project_file_read::read_project_text_path(&path_for_read)
        })
        .await
        else {
            return error(
                "edit_read_failed",
                "project file could not be read for editing",
            );
        };
        let current_hash = ContentHash::sha256(current.as_bytes());
        if current_hash != read_receipt.hash {
            invalidate_read(runtime, project, run.owner, run.run, &raw_path);
            return error(
                "file_changed",
                "project file changed since it was read; read it again",
            );
        }
        let (updated, count) =
            match replace_text_to_file(&current, old_string, new_string, replace_all) {
                Ok(Some(result)) => result,
                Ok(None) => {
                    return error(
                        "edit_match_failed",
                        "old_string must match the file exactly once unless replace_all is true",
                    );
                }
                Err(_) => {
                    return error("edit_failed", "edited project file could not be prepared");
                }
            };
        (updated, count, current_hash)
    };

    invalidate_read(runtime, project, run.owner, run.run, &raw_path);
    match runtime
        .write_project_file_from_reader_for_turn(
            project,
            root,
            mutation,
            target,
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
                        "edited {raw_path} ({count} match{}); undo is unavailable for this tool round because a complete before-image was not retained",
                        if count == 1 { "" } else { "es" }
                    )
                } else {
                    format!(
                        "edited {raw_path} ({count} match{})",
                        if count == 1 { "" } else { "es" }
                    )
                },
            }],
        },
        Ok(None) => error(
            "edit_conflict",
            "project file changed before the edit could be installed",
        ),
        Err(ProjectMutationWriteError::Runtime(RuntimeError::Provider(
            hull_providers::ProviderError::Cancelled,
        ))) => ToolOutcome::Cancelled,
        Err(ProjectMutationWriteError::InvalidPath) => {
            error("edit_failed", "project edit target is no longer valid")
        }
        Err(ProjectMutationWriteError::OutcomeUnknown) => error(
            "outcome_unknown",
            "the edit may have been installed; inspect the file before retrying",
        ),
        Err(ProjectMutationWriteError::InstalledButUnrecorded(cause)) => {
            tracing::warn!(error = %cause, "project edit was installed but undo bookkeeping failed");
            error(
                "outcome_unknown",
                "the edit was installed but its undo record could not be completed; inspect the file before retrying",
            )
        }
        Err(ProjectMutationWriteError::Runtime(_)) => {
            error("edit_failed", "project edit could not be installed")
        }
    }
}

pub(super) use crate::tools::tool_error as error;

#[derive(Debug)]
enum PageEditError {
    Io,
    Changed,
    MatchFailed,
    Cancelled,
}

#[derive(Clone, Copy, Default)]
struct LineEndingCounts {
    crlf: u64,
    lf: u64,
    cr: u64,
}

fn replace_page_to_file(
    target: &ProjectMutationTarget,
    offset: u64,
    old: &str,
    new: &str,
    expected_hash: &ContentHash,
    cancellation: &CancellationToken,
) -> Result<Option<(File, usize)>, PageEditError> {
    if old.is_empty() {
        return Ok(None);
    }
    crate::project_file_write::verify_target_identity(target)
        .map_err(|_| PageEditError::Changed)?;
    let mut source = crate::project_file_read::open_project_path(&target.absolute_path)
        .map_err(|_| PageEditError::Io)?;
    let before = source.metadata().map_err(|_| PageEditError::Io)?;
    let (observed_hash, source_endings, source_len) = scan_file(&mut source, cancellation)?;
    let after_scan = source.metadata().map_err(|_| PageEditError::Io)?;
    crate::project_file_write::verify_target_identity(target)
        .map_err(|_| PageEditError::Changed)?;
    if observed_hash != *expected_hash
        || source_len != before.len()
        || before.len() != after_scan.len()
        || before.modified().ok() != after_scan.modified().ok()
    {
        return Err(PageEditError::Changed);
    }
    let old_len = u64::try_from(old.len()).map_err(|_| PageEditError::MatchFailed)?;
    let replace_end = offset
        .checked_add(old_len)
        .ok_or(PageEditError::MatchFailed)?;
    if replace_end > source_len {
        return Err(PageEditError::MatchFailed);
    }

    source
        .seek(SeekFrom::Start(0))
        .map_err(|_| PageEditError::Io)?;
    let mut output = tempfile::tempfile().map_err(|_| PageEditError::Io)?;
    let mut second_hash = Sha256::new();
    copy_source_range(
        &mut source,
        &mut output,
        offset,
        &mut second_hash,
        cancellation,
    )?;

    let mut observed_old = vec![0; old.len()];
    source
        .read_exact(&mut observed_old)
        .map_err(|_| PageEditError::Changed)?;
    second_hash.update(&observed_old);
    if observed_old != old.as_bytes() {
        return Err(PageEditError::MatchFailed);
    }

    let suffix_len = source_len - replace_end;
    source
        .seek(SeekFrom::Start(replace_end))
        .map_err(|_| PageEditError::Io)?;
    let normalized = new.replace("\r\n", "\n").replace('\r', "\n");
    let replacement = adapt_line_endings_to_counts(
        &normalized,
        count_line_endings(old.as_bytes()),
        source_endings,
    );
    output
        .write_all(replacement.as_bytes())
        .map_err(|_| PageEditError::Io)?;
    copy_source_range(
        &mut source,
        &mut output,
        suffix_len,
        &mut second_hash,
        cancellation,
    )?;
    if cancellation.is_cancelled() {
        return Err(PageEditError::Cancelled);
    }
    if content_hash(second_hash)? != *expected_hash {
        return Err(PageEditError::Changed);
    }
    let after_copy = source.metadata().map_err(|_| PageEditError::Io)?;
    if before.len() != after_copy.len() || before.modified().ok() != after_copy.modified().ok() {
        return Err(PageEditError::Changed);
    }
    output
        .seek(SeekFrom::Start(0))
        .map_err(|_| PageEditError::Io)?;
    Ok(Some((output, 1)))
}

fn scan_file(
    file: &mut File,
    cancellation: &CancellationToken,
) -> Result<(ContentHash, LineEndingCounts, u64), PageEditError> {
    file.seek(SeekFrom::Start(0))
        .map_err(|_| PageEditError::Io)?;
    let mut digest = Sha256::new();
    let mut endings = LineEndingCounts::default();
    let mut pending_cr = false;
    let mut total = 0_u64;
    let mut buffer = [0; 8192];
    loop {
        if cancellation.is_cancelled() {
            return Err(PageEditError::Cancelled);
        }
        let read = match file.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => read,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => return Err(PageEditError::Io),
        };
        total = total.checked_add(read as u64).ok_or(PageEditError::Io)?;
        digest.update(&buffer[..read]);
        count_stream_line_endings(&buffer[..read], &mut endings, &mut pending_cr);
    }
    if pending_cr {
        endings.cr += 1;
    }
    Ok((content_hash(digest)?, endings, total))
}

fn copy_source_range(
    source: &mut File,
    output: &mut File,
    mut remaining: u64,
    digest: &mut Sha256,
    cancellation: &CancellationToken,
) -> Result<(), PageEditError> {
    let mut buffer = [0; 8192];
    while remaining > 0 {
        if cancellation.is_cancelled() {
            return Err(PageEditError::Cancelled);
        }
        let limit =
            usize::try_from(remaining.min(buffer.len() as u64)).map_err(|_| PageEditError::Io)?;
        let read = match source.read(&mut buffer[..limit]) {
            Ok(0) => return Err(PageEditError::Changed),
            Ok(read) => read,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => return Err(PageEditError::Io),
        };
        digest.update(&buffer[..read]);
        output
            .write_all(&buffer[..read])
            .map_err(|_| PageEditError::Io)?;
        remaining -= read as u64;
    }
    Ok(())
}

fn content_hash(digest: Sha256) -> Result<ContentHash, PageEditError> {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let bytes = digest.finalize();
    let mut encoded = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        encoded.push(char::from(HEX[usize::from(byte >> 4)]));
        encoded.push(char::from(HEX[usize::from(byte & 0x0f)]));
    }
    ContentHash::new(encoded).map_err(|_| PageEditError::Io)
}

fn count_stream_line_endings(bytes: &[u8], counts: &mut LineEndingCounts, pending_cr: &mut bool) {
    for byte in bytes {
        if *pending_cr {
            if *byte == b'\n' {
                counts.crlf += 1;
                *pending_cr = false;
                continue;
            }
            counts.cr += 1;
            *pending_cr = false;
        }
        if *byte == b'\r' {
            *pending_cr = true;
        } else if *byte == b'\n' {
            counts.lf += 1;
        }
    }
}

fn count_line_endings(bytes: &[u8]) -> LineEndingCounts {
    let mut counts = LineEndingCounts::default();
    let mut pending_cr = false;
    count_stream_line_endings(bytes, &mut counts, &mut pending_cr);
    if pending_cr {
        counts.cr += 1;
    }
    counts
}

fn adapt_line_endings_to_counts(
    replacement: &str,
    matched: LineEndingCounts,
    source: LineEndingCounts,
) -> String {
    let style = if matched.crlf + matched.lf + matched.cr == 0 {
        source
    } else {
        matched
    };
    if style.crlf >= style.lf && style.crlf >= style.cr && style.crlf > 0 {
        replacement.replace('\n', "\r\n")
    } else if style.cr > style.lf && style.cr > 0 {
        replacement.replace('\n', "\r")
    } else {
        replacement.to_owned()
    }
}

fn replace_text_to_file(
    source: &str,
    old: &str,
    new: &str,
    replace_all: bool,
) -> Result<Option<(File, usize)>, std::io::Error> {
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
    let mut output = tempfile::tempfile()?;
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
    output.seek(SeekFrom::Start(0))?;
    Ok(Some((output, count)))
}

fn write_edit_part(
    output: &mut File,
    output_len: &mut usize,
    bytes: &[u8],
) -> Result<(), std::io::Error> {
    let next_len = output_len
        .checked_add(bytes.len())
        .ok_or_else(|| std::io::Error::other("project edit output length overflow"))?;
    output.write_all(bytes)?;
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
    adapt_line_endings_to_counts(
        replacement,
        count_line_endings(matched.as_bytes()),
        count_line_endings(source.as_bytes()),
    )
}

#[cfg(test)]
mod tests {
    use super::{ReadLedger, ReadReceipt, replace_page_to_file, replace_text_to_file};
    use hull_core::{ContentHash, ProjectId, RunId, SeatId};
    use hull_store::ProjectMutationEntryIdentity;
    use std::io::Read;
    use tokio_util::sync::CancellationToken;

    fn identity() -> ProjectMutationEntryIdentity {
        ProjectMutationEntryIdentity {
            parent_device: 1,
            parent_inode: 2,
            leaf_name_hex: "66696c65".to_owned(),
        }
    }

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
        ledger.record(
            (project, seat, run, 1, "src/lib.rs".to_owned()),
            ReadReceipt {
                hash: hash.clone(),
                page_range: None,
                identity: identity(),
            },
        );

        assert!(
            ledger
                .take_for_edit(project, seat, other_run, 2, "src/lib.rs")
                .is_none()
        );
        assert_eq!(
            ledger.take_for_edit(project, seat, run, 2, "src/lib.rs"),
            Some(ReadReceipt {
                hash,
                page_range: None,
                identity: identity(),
            })
        );
        assert!(
            ledger
                .take_for_edit(project, seat, run, 2, "src/lib.rs")
                .is_none()
        );
    }

    #[test]
    fn edit_requires_a_runtime_read_receipt_for_external_paths() {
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

    #[test]
    fn page_edit_preserves_replacement_newline_before_untouched_suffix_newline() {
        let directory = tempfile::tempdir().unwrap();
        let source = b"x\nrest";
        std::fs::write(directory.path().join("notes.txt"), source).unwrap();
        let target = crate::project_file_write::resolve_project_mutation_target(
            directory.path(),
            "notes.txt",
            false,
        )
        .unwrap();
        let (mut edited, count) = replace_page_to_file(
            &target,
            0,
            "x",
            "y\n",
            &ContentHash::sha256(source),
            &CancellationToken::new(),
        )
        .unwrap()
        .unwrap();
        let mut result = String::new();
        edited.read_to_string(&mut result).unwrap();

        assert_eq!(count, 1);
        assert_eq!(result, "y\n\nrest");
    }
}
