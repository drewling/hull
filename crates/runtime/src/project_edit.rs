use crate::Runtime;
use crate::project_file_write::{ProjectMutationEntryIdentity, ProjectMutationTarget};
use crate::project_mutation::ProjectMutationWriteError;
use hull_core::{ContentHash, ProjectId, RunContext, RunId, SeatId, ToolCall, ToolOutcome};
use sha2::{Digest, Sha256};
use std::{
    collections::VecDeque,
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
    receipts: VecDeque<(ReadReceiptKey, ReadReceipt)>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct ReadReceipt {
    pub(super) hash: ContentHash,
    pub(super) page_range: Option<Range<u64>>,
    pub(super) identity: ProjectMutationEntryIdentity,
    /// A successful edit or patch can safely feed a later sibling in the same batch.
    pub(super) usable_in_same_round: bool,
}

impl ReadLedger {
    fn record(&mut self, key: ReadReceiptKey, receipt: ReadReceipt) {
        self.receipts.retain(|(saved, _)| saved != &key);
        self.receipts.push_back((key, receipt));
        if self.receipts.len() > MAX_READ_LEDGER_ENTRIES {
            self.receipts.pop_front();
        }
    }

    /// The latest earlier-round read of the path. A failed edit or patch leaves it in place;
    /// success, a changed file or a new read replaces it.
    fn receipt_for_edit(
        &self,
        project: ProjectId,
        seat: SeatId,
        run: RunId,
        edit_round: u64,
        path: &str,
    ) -> Option<ReadReceipt> {
        self.receipts
            .iter()
            .filter(|(key, receipt)| {
                key.0 == project
                    && key.1 == seat
                    && key.2 == run
                    && (key.3 < edit_round || (key.3 == edit_round && receipt.usable_in_same_round))
                    && key.4 == path
            })
            .max_by_key(|(key, _)| key.3)
            .map(|(_, receipt)| receipt.clone())
    }

    fn remove_path_receipts(&mut self, project: ProjectId, seat: SeatId, run: RunId, path: &str) {
        self.receipts.retain(|(key, _)| {
            !(key.0 == project && key.1 == seat && key.2 == run && key.4 == path)
        });
    }
}

pub(super) fn record_read(runtime: &Runtime, key: ReadReceiptKey, receipt: ReadReceipt) {
    runtime
        .inner
        .project_file_reads
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .record(key, receipt);
}

/// Record the version Hull just installed so a later sibling in the same batch can use it.
pub(super) fn record_installed_read(runtime: &Runtime, key: ReadReceiptKey, receipt: ReadReceipt) {
    record_read(runtime, key, receipt);
}

pub(super) fn read_receipt(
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
        .receipt_for_edit(project, seat, run, edit_round, path)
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
    selection: (ProjectId, bool),
    root: PathBuf,
    run: &RunContext,
    tool_round: u64,
    call: &ToolCall,
    cancellation: CancellationToken,
) -> ToolOutcome {
    let (project, validated_target) = selection;
    if cancellation.is_cancelled() {
        return ToolOutcome::Cancelled;
    }
    if run.project() != Some(project) && !validated_target {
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

    let Some(read_receipt) =
        read_receipt(runtime, project, run.owner, run.run, tool_round, &raw_path)
    else {
        let message = if read_receipt(
            runtime,
            project,
            run.owner,
            run.run,
            tool_round.saturating_add(1),
            &raw_path,
        )
        .is_some()
        {
            "the file was read in this response; use that result in your next response"
        } else {
            "read the project file before editing it"
        };
        return error("read_required", message);
    };
    let whole_file_read = read_receipt.page_range.is_none();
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
                format!(
                    "offset and old_string must lie inside the bytes read, {}..{}; use an offset in that range or read the page that holds the text",
                    page_range.start, page_range.end
                ),
            );
        };
        if version
            .as_ref()
            .is_some_and(|version| *version != read_receipt.hash)
        {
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
        let page_for_edit = page_range.clone();
        let prepared = tokio::task::spawn_blocking(move || {
            replace_page_to_file(
                &target_for_edit,
                &page_for_edit,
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
            Ok(Ok(None)) => {
                return error("edit_match_failed", "old_string does not match at offset");
            }
            Ok(Err(PageEditError::MatchFailed(found))) => {
                return error(
                    "edit_match_failed",
                    page_mismatch_message(offset, &page_range, &found),
                );
            }
            Ok(Err(PageEditError::Changed)) => {
                invalidate_read(runtime, project, run.owner, run.run, &raw_path);
                return error(
                    "file_changed",
                    "project file changed since the page was read",
                );
            }
            Ok(Err(PageEditError::Cancelled)) => return ToolOutcome::Cancelled,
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
    let identity = target.identity.clone();
    match runtime
        .write_project_file(
            target,
            run.owner,
            Some(current_hash),
            Some(updated),
            cancellation,
        )
        .await
    {
        Ok(Some(written)) => {
            if whole_file_read {
                // The agent saw the whole file and wrote this content, so it may edit again.
                record_installed_read(
                    runtime,
                    (project, run.owner, run.run, tool_round, raw_path.clone()),
                    ReadReceipt {
                        hash: written.new_hash,
                        page_range: None,
                        identity,
                        usable_in_same_round: true,
                    },
                );
            }
            crate::tools::tool_success(format!(
                "edited {raw_path} ({count} match{})",
                if count == 1 { "" } else { "es" }
            ))
        }
        Ok(None) => error(
            "edit_conflict",
            "project file changed before the edit could be installed",
        ),
        Err(ProjectMutationWriteError::Cancelled) => ToolOutcome::Cancelled,
        Err(ProjectMutationWriteError::Claimed(holder)) => {
            error("file_claimed", &runtime.file_claim_message(holder).await)
        }
        Err(ProjectMutationWriteError::InvalidPath) => {
            error("edit_failed", "project edit target is no longer valid")
        }
        Err(ProjectMutationWriteError::OutcomeUnknown) => {
            error("edit_failed", "project edit could not be completed")
        }
    }
}

pub(super) use crate::tools::tool_error as error;

#[derive(Debug)]
enum PageEditError {
    Io,
    Changed,
    /// Absolute offsets where `old_string` occurs inside the unchanged bytes the agent read.
    MatchFailed(Vec<u64>),
    Cancelled,
}

#[derive(Clone, Copy, Default)]
struct LineEndingCounts {
    crlf: u64,
    lf: u64,
    cr: u64,
}

const MAX_REPORTED_MATCHES: usize = 5;

fn page_mismatch_message(offset: u64, page: &Range<u64>, found: &[u64]) -> String {
    let (start, end) = (page.start, page.end);
    let head =
        format!("old_string does not match at byte offset {offset} (bytes read: {start}..{end}).");
    match found {
        [] => format!("{head} It does not occur in those bytes; read the page that holds it."),
        [only] => format!(
            "{head} It occurs once in those bytes, at offset {only}; retry with that offset."
        ),
        many => {
            let list = many
                .iter()
                .map(u64::to_string)
                .collect::<Vec<_>>()
                .join(", ");
            format!(
                "{head} It occurs at offsets {list} (first {MAX_REPORTED_MATCHES} shown); choose the intended one."
            )
        }
    }
}

/// Where `old` occurs in the page bytes, read only after the whole-file hash matched the read.
fn find_in_page(
    source: &mut File,
    page: &Range<u64>,
    old: &str,
) -> Result<Vec<u64>, PageEditError> {
    let len = usize::try_from(page.end - page.start).map_err(|_| PageEditError::Io)?;
    source
        .seek(SeekFrom::Start(page.start))
        .map_err(|_| PageEditError::Io)?;
    let mut bytes = vec![0; len];
    source
        .read_exact(&mut bytes)
        .map_err(|_| PageEditError::Changed)?;
    Ok(bytes
        .windows(old.len())
        .enumerate()
        .filter(|(_, candidate)| *candidate == old.as_bytes())
        .take(MAX_REPORTED_MATCHES)
        .map(|(at, _)| page.start + at as u64)
        .collect())
}

fn replace_page_to_file(
    target: &ProjectMutationTarget,
    page: &Range<u64>,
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
    let old_len = u64::try_from(old.len()).map_err(|_| PageEditError::Io)?;
    let replace_end = offset
        .checked_add(old_len)
        .ok_or(PageEditError::MatchFailed(Vec::new()))?;
    if replace_end > source_len {
        return Err(PageEditError::MatchFailed(Vec::new()));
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
        let found = find_in_page(&mut source, page, old)?;
        let after = source.metadata().map_err(|_| PageEditError::Io)?;
        if before.len() != after.len() || before.modified().ok() != after.modified().ok() {
            return Err(PageEditError::Changed);
        }
        return Err(PageEditError::MatchFailed(found));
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
    if ContentHash::from_sha256_digest(second_hash.finalize().into()) != *expected_hash {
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
    Ok((
        ContentHash::from_sha256_digest(digest.finalize().into()),
        endings,
        total,
    ))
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
    let mut source_cursor = 0;
    for range in matches {
        output.write_all(&source.as_bytes()[source_cursor..range.start])?;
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
        output.write_all(replacement.as_bytes())?;
        source_cursor = range.end;
    }
    output.write_all(&source.as_bytes()[source_cursor..])?;
    output.seek(SeekFrom::Start(0))?;
    Ok(Some((output, count)))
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
mod tests;
