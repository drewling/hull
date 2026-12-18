use crate::Runtime;
use crate::project_file_write::{ProjectMutationEntryIdentity, ProjectMutationTarget};
use crate::project_mutation::ProjectMutationWriteError;
use hull_core::{
    ContentHash, ProjectId, RunContext, RunId, SeatId, ToolCall, ToolCallId, ToolOutcome,
};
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
type ReadReceiptKey = (ProjectId, SeatId, RunId, u64, Option<ToolCallId>, String);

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

    fn receipt_for_edit(
        &self,
        project: ProjectId,
        seat: SeatId,
        run: RunId,
        edit_round: u64,
        code_mode_scope: Option<ToolCallId>,
        path: &str,
    ) -> Result<ReadReceipt, &'static str> {
        let (key, receipt) = self
            .receipts
            .iter()
            .filter(|(key, _)| {
                key.0 == project
                    && key.1 == seat
                    && key.2 == run
                    && key.3 <= edit_round
                    && key.5 == path
                    && (key.3 != edit_round || key.4 == code_mode_scope)
            })
            .max_by_key(|(key, _)| key.3)
            .ok_or("read this file with project.read_file in this run, using this exact path, then edit it in a later response or later in the same code_mode script. A read from an earlier run, another path to the file, or shell output does not count")?;
        if key.3 == edit_round && !receipt.usable_in_same_round {
            return Err("the file was read in this response. Use that result in a later response");
        }
        Ok(receipt.clone())
    }

    fn remove_path_receipts(&mut self, project: ProjectId, seat: SeatId, run: RunId, path: &str) {
        self.receipts.retain(|(key, _)| {
            !(key.0 == project && key.1 == seat && key.2 == run && key.5 == path)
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

pub(super) fn read_receipt(
    runtime: &Runtime,
    project: ProjectId,
    seat: SeatId,
    run: RunId,
    edit_round: u64,
    code_mode_scope: Option<ToolCallId>,
    path: &str,
) -> Result<ReadReceipt, &'static str> {
    runtime
        .inner
        .project_file_reads
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .receipt_for_edit(project, seat, run, edit_round, code_mode_scope, path)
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
    code_mode_scope: Option<ToolCallId>,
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

    let read_receipt = match read_receipt(
        runtime,
        project,
        run.owner,
        run.run,
        tool_round,
        code_mode_scope,
        &raw_path,
    ) {
        Ok(receipt) => receipt,
        Err(message) => return error("read_required", message),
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

    let version = call
        .arguments()
        .get("version")
        .and_then(serde_json::Value::as_str)
        .and_then(|value| ContentHash::new(value).ok());
    if version.is_some_and(|version| version != read_receipt.hash) {
        return error(
            "file_changed",
            "edit version must match the immediately preceding read",
        );
    }
    let (updated, count, current_hash) = if let Some(page_range) = read_receipt.page_range {
        let offset = call
            .arguments()
            .get("offset")
            .and_then(serde_json::Value::as_u64);
        if replace_all {
            return error(
                "invalid_edit",
                "replace_all needs a whole-file read; edits to a page replace one match",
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
            Ok(Ok(result)) => result,
            Ok(Err(PageEditError::MatchFailed(found))) => {
                return error(
                    "edit_match_failed",
                    page_mismatch_message(&page_range, &found),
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
        let (updated, count) = match replace_text_to_file(
            &current,
            old_string,
            new_string,
            replace_all,
        ) {
            Ok(Ok(result)) => result,
            Ok(Err(0)) => {
                return error(
                    "edit_match_failed",
                    "old_string does not occur in the file; copy it exactly from your read",
                );
            }
            Ok(Err(found)) => {
                let advice = if replace_all {
                    "some of them differ from old_string in whitespace or line endings; copy it exactly from your read"
                } else {
                    "include more surrounding text to pick one, or set replace_all"
                };
                return error(
                    "edit_match_failed",
                    format!("old_string matches {found} places in the file; {advice}"),
                );
            }
            Err(_) => {
                return error("edit_failed", "edited project file could not be prepared");
            }
        };
        (updated, count, current_hash)
    };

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
            invalidate_read(runtime, project, run.owner, run.run, &raw_path);
            if whole_file_read {
                // The agent saw the whole file and wrote this content, so it may edit again.
                record_read(
                    runtime,
                    (
                        project,
                        run.owner,
                        run.run,
                        tool_round,
                        code_mode_scope,
                        raw_path.clone(),
                    ),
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
    /// No single match: where `old_string` occurs inside the unchanged bytes the agent read.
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

fn page_mismatch_message(page: &Range<u64>, found: &[u64]) -> String {
    let (start, end) = (page.start, page.end);
    match found {
        [] => format!(
            "old_string does not occur in the bytes read, {start}..{end}; copy it exactly, or read the page that holds it."
        ),
        [only] => format!(
            "old_string occurs at offset {only} in the bytes read, and again elsewhere in the file. Pass offset {only} to edit the one you read."
        ),
        many => {
            let list = many
                .iter()
                .map(u64::to_string)
                .collect::<Vec<_>>()
                .join(", ");
            format!(
                "old_string occurs at offsets {list} (first {MAX_REPORTED_MATCHES} shown); pass the offset of the intended one."
            )
        }
    }
}

/// The first `limit` places `old` occurs in a range of the file, overlaps included.
fn find_matches(
    source: &mut File,
    range: &Range<u64>,
    old: &str,
    limit: usize,
    cancellation: &CancellationToken,
) -> Result<Vec<u64>, PageEditError> {
    source
        .seek(SeekFrom::Start(range.start))
        .map_err(|_| PageEditError::Io)?;
    let mut remaining = source.take(range.end - range.start);
    let mut window = Vec::new();
    let mut window_start = range.start;
    let mut found = Vec::new();
    loop {
        if cancellation.is_cancelled() {
            return Err(PageEditError::Cancelled);
        }
        let read = remaining
            .by_ref()
            .take(64 * 1024)
            .read_to_end(&mut window)
            .map_err(|_| PageEditError::Io)?;
        if read == 0 {
            return Ok(found);
        }
        for (at, candidate) in window.windows(old.len()).enumerate() {
            if candidate == old.as_bytes() {
                found.push(window_start + at as u64);
                if found.len() == limit {
                    return Ok(found);
                }
            }
        }
        // Keep the tail that could begin a match ending in the next read.
        let searched = (window.len() + 1).saturating_sub(old.len());
        window.drain(..searched);
        window_start += searched as u64;
    }
}

/// Where a page edit applies: the match at `offset` when there is one, otherwise the file's only
/// match, which must lie in the bytes the agent read.
fn locate_page_match(
    source: &mut File,
    page: &Range<u64>,
    offset: Option<u64>,
    old: &str,
    source_len: u64,
    cancellation: &CancellationToken,
) -> Result<u64, PageEditError> {
    if let Some(offset) = offset
        && offset >= page.start
        && let Some(end) = offset.checked_add(old.len() as u64)
        && end <= page.end
        && !find_matches(source, &(offset..end), old, 1, cancellation)?.is_empty()
    {
        return Ok(offset);
    }
    let found = find_matches(source, page, old, MAX_REPORTED_MATCHES, cancellation)?;
    if let [only] = found.as_slice()
        && find_matches(source, &(0..source_len), old, 2, cancellation)?.len() == 1
    {
        return Ok(*only);
    }
    Err(PageEditError::MatchFailed(found))
}

fn replace_page_to_file(
    target: &ProjectMutationTarget,
    page: &Range<u64>,
    offset: Option<u64>,
    old: &str,
    new: &str,
    expected_hash: &ContentHash,
    cancellation: &CancellationToken,
) -> Result<(File, usize), PageEditError> {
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
    let offset = locate_page_match(&mut source, page, offset, old, source_len, cancellation)?;
    let replace_end = offset + old.len() as u64;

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
        return Err(PageEditError::Changed);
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
    Ok((output, 1))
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

/// The edited file and how many matches it replaced, or how many matches made it ambiguous.
fn replace_text_to_file(
    source: &str,
    old: &str,
    new: &str,
    replace_all: bool,
) -> Result<Result<(File, usize), usize>, std::io::Error> {
    let exact: Vec<_> = source
        .match_indices(old)
        .map(|(at, _)| at..at + old.len())
        .collect();
    let (normalized_source, source_map) = normalize_with_offsets(source);
    let normalized_old = normalize_with_offsets(old).0;
    if normalized_old.is_empty() {
        return Ok(Err(exact.len()));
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
            return Ok(Err(normalized_matches.len()));
        }
        exact
    };
    if matches.is_empty() || (!replace_all && matches.len() != 1) {
        return Ok(Err(matches.len()));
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
    Ok(Ok((output, count)))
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
