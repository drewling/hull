use std::{
    collections::BTreeSet,
    fs::{self, File},
    io::{Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
};

use hull_core::ProjectRelativePath;
use thiserror::Error;

use crate::{Runtime, project_mutation::ProjectMutationContext};
use hull_core::{ContentBlock, ContentHash, ProjectId, ToolCall, ToolOutcome};
use hull_store::{
    ProjectMutationCapture, StagedWriteBatchMember, StagedWriteBatchOutcome, StoreError,
};
use tokio_util::sync::CancellationToken;

const BEGIN: &str = "*** Begin Patch";
const END: &str = "*** End Patch";
const ADD: &str = "*** Add File: ";
const UPDATE: &str = "*** Update File: ";
const DELETE: &str = "*** Delete File: ";
const END_OF_FILE: &str = "*** End of File";
const MAX_BEFORE_IMAGE_BYTES: u64 = 8 * 1024 * 1024;

#[derive(Clone, Debug, Eq, PartialEq)]
enum Operation {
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
struct Hunk {
    section: Option<String>,
    lines: Vec<HunkLine>,
    end_of_file: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
enum HunkLine {
    Context(String),
    Remove(String),
    Add(String),
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct SourceLine {
    text: String,
    ending: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct PlannedFileChange {
    pub(crate) path: ProjectRelativePath,
    pub(crate) before: Option<Vec<u8>>,
    pub(crate) after: Option<Vec<u8>>,
}

struct StreamPlannedFileChange {
    path: ProjectRelativePath,
    before_hash: Option<ContentHash>,
    after: Option<File>,
}

struct PlannedAfter<T> {
    content: T,
    bytes: u64,
}

#[derive(Clone, Debug, Eq, Error, PartialEq)]
pub(crate) enum ApplyPatchError {
    #[error("invalid V4A patch: {0}")]
    InvalidPatch(&'static str),
    #[error("patch path is invalid")]
    InvalidPath,
    #[error("patch target's parent directory does not exist")]
    MissingParentDirectory,
    #[error("patch path appears more than once")]
    DuplicatePath,
    #[error("patch target does not match the file")]
    InvalidContext,
    #[error("patch operation does not match the file state")]
    InvalidFileState,
    #[error("an existing project file is larger than the 8 MiB undo snapshot limit")]
    BeforeImageTooLarge,
    #[error("project files could not be staged safely")]
    FilesystemFailure,
    #[error("patch or resulting file exceeds the 8 MiB limit")]
    PatchTooLarge,
}

struct CapturedSnapshot {
    path: ProjectRelativePath,
    capture: ProjectMutationCapture,
}

pub(crate) struct SnapshotRestoreReport {
    pub(crate) restored_paths: Vec<ProjectRelativePath>,
    pub(crate) already_restored_paths: Vec<ProjectRelativePath>,
    pub(crate) conflicts: Vec<super::project_undo::ProjectUndoConflict>,
}

pub(crate) async fn restore_project_mutation_snapshots(
    root: PathBuf,
    snapshots: Vec<hull_store::ProjectMutationSnapshot>,
) -> Result<SnapshotRestoreReport, String> {
    let root = fs::canonicalize(root).map_err(|_| "project root is unavailable".to_owned())?;
    if !root.is_dir() {
        return Err("project root is not a directory".to_owned());
    }
    let root_identity = root.to_string_lossy().into_owned();
    let mut planned = Vec::new();
    let mut already_restored_paths = Vec::new();
    let mut conflicts = Vec::new();

    for snapshot in snapshots {
        if snapshot.state != hull_store::ProjectMutationSnapshotState::Installed {
            continue;
        }
        if snapshot.root_identity != root_identity {
            conflicts.push(super::project_undo::ProjectUndoConflict {
                path: snapshot.path,
                reason: "project folder changed since this undo was saved".to_owned(),
            });
            continue;
        }
        let Ok(current) = read_project_file(&root, &snapshot.path) else {
            conflicts.push(super::project_undo::ProjectUndoConflict {
                path: snapshot.path,
                reason: "path is unsafe or cannot be read".to_owned(),
            });
            continue;
        };
        let current_hash = current.as_deref().map(ContentHash::sha256);
        if current_hash == snapshot.before_hash {
            already_restored_paths.push(snapshot.path);
            continue;
        }
        if current_hash != snapshot.after_hash {
            conflicts.push(super::project_undo::ProjectUndoConflict {
                path: snapshot.path,
                reason: "file changed since this undo was saved".to_owned(),
            });
            continue;
        }
        planned.push(PlannedFileChange {
            path: snapshot.path,
            before: current,
            after: snapshot.before_bytes,
        });
    }

    let restored_paths = if planned.is_empty() {
        Vec::new()
    } else {
        let paths = planned.iter().map(|change| change.path.clone()).collect();
        install_patch(&root, planned, CancellationToken::new())
            .await
            .1
            .map_err(tool_outcome_message)?;
        paths
    };
    Ok(SnapshotRestoreReport {
        restored_paths,
        already_restored_paths,
        conflicts,
    })
}

fn tool_outcome_message(outcome: ToolOutcome) -> String {
    match outcome {
        ToolOutcome::Error { message, .. } => message,
        ToolOutcome::Denied { reason } | ToolOutcome::Unknown { reason } => reason,
        ToolOutcome::Cancelled => "undo was cancelled".to_owned(),
        ToolOutcome::Success { .. } => "undo did not complete".to_owned(),
    }
}

impl Runtime {
    #[allow(clippy::too_many_lines)]
    pub(crate) async fn apply_project_patch(
        &self,
        project: ProjectId,
        root: PathBuf,
        context: &ProjectMutationContext,
        call: &ToolCall,
        cancellation: CancellationToken,
    ) -> ToolOutcome {
        if context.run.scope.project() != project {
            return patch_error("project_denied", "patch is outside the authorized project");
        }
        if cancellation.is_cancelled() {
            return patch_error("cancelled", "patch was cancelled before it started");
        }
        let Some(patch) = call
            .arguments()
            .get("patch")
            .and_then(serde_json::Value::as_str)
        else {
            return patch_error("invalid_patch", "patch must be a V4A patch string");
        };
        let planned = match validate_project_patch(root.clone(), patch.to_owned()).await {
            Ok(planned) => planned,
            Err(error) => return error,
        };
        if cancellation.is_cancelled() {
            return patch_error("cancelled", "patch was cancelled before any files changed");
        }

        let _admission = self.project_write_admission_gate(project).await;
        let captures = match self
            .capture_patch_snapshots(project, &root, context, &planned)
            .await
        {
            Ok(captures) => captures,
            Err(error) => return patch_error("snapshot_failed", &error),
        };
        if cancellation.is_cancelled() {
            self.discard_patch_captures(project, context, &captures)
                .await;
            return patch_error("cancelled", "patch was cancelled before installation");
        }

        let batch_id = hull_core::CommandId::from_uuid(call.id().as_uuid());
        let planned_count = planned.len();
        let members = planned
            .into_iter()
            .zip(&captures)
            .map(|(change, captured)| StagedWriteBatchMember {
                path: change.path,
                expected_hash: change.before_hash,
                after: change.after,
                discard_snapshot_on_rollback: captured.capture.newly_captured,
                undo_unavailable_on_install: false,
            })
            .collect::<Vec<_>>();
        let prepare_root = root.clone();
        let run = context.run.run;
        let tool_round = context.tool_round;
        let fence = context.fence();
        let prepared = self
            .store_call(move |store| {
                store.prepare_staged_write_batch(
                    batch_id,
                    prepare_root,
                    project,
                    run,
                    tool_round,
                    members,
                    fence,
                )
            })
            .await;
        if let Err(error) = prepared {
            self.discard_patch_captures(project, context, &captures)
                .await;
            return patch_error("snapshot_failed", &error.to_string());
        }
        if cancellation.is_cancelled() {
            let recovery_root = root.clone();
            let recovery = self
                .store_call(move |store| {
                    store.reconcile_staged_write_batches_for_project(
                        recovery_root,
                        project,
                        crate::DEFAULT_STARTUP_RECOVERY_LIMIT,
                    )
                })
                .await;
            return match recovery {
                Ok(results) => match results
                    .into_iter()
                    .find(|result| result.command_id == batch_id)
                    .map(|result| result.outcome)
                {
                    Some(StagedWriteBatchOutcome::RolledBack) => {
                        patch_error("cancelled", "patch was cancelled before installation")
                    }
                    Some(StagedWriteBatchOutcome::Installed) => ToolOutcome::Success {
                        content: vec![ContentBlock::Text {
                            text: format!("Applied patch to {planned_count} project files."),
                        }],
                    },
                    Some(StagedWriteBatchOutcome::Conflict) | None => patch_error(
                        "recovery_required",
                        "patch cancellation requires project recovery before more files can change",
                    ),
                },
                Err(_) => patch_error(
                    "recovery_required",
                    "patch cancellation requires project recovery before more files can change",
                ),
            };
        }
        let install_root = root.clone();
        let fence = context.fence();
        let installed = self
            .store_call(move |store| {
                store.install_staged_write_batch(install_root, batch_id, fence)
            })
            .await;
        let result = match installed {
            Ok(result) => result,
            Err(error) => {
                return patch_error(
                    "recovery_required",
                    &format!("patch installation requires project recovery: {error}"),
                );
            }
        };
        match result.outcome {
            StagedWriteBatchOutcome::Installed => ToolOutcome::Success {
                content: vec![ContentBlock::Text {
                    text: format!("Applied patch to {planned_count} project files."),
                }],
            },
            StagedWriteBatchOutcome::RolledBack => patch_error(
                "patch_rolled_back",
                "patch installation failed and Store restored every unchanged file",
            ),
            StagedWriteBatchOutcome::Conflict => patch_error(
                "recovery_required",
                &format!(
                    "patch could not be fully rolled back safely; resolve project recovery before continuing: {}",
                    result
                        .members
                        .iter()
                        .filter_map(|member| member
                            .conflict_reason
                            .map(|reason| { format!("{} ({reason:?})", member.path) }))
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
            ),
        }
    }

    async fn capture_patch_snapshots(
        &self,
        project: ProjectId,
        root: &Path,
        context: &ProjectMutationContext,
        changes: &[StreamPlannedFileChange],
    ) -> Result<Vec<CapturedSnapshot>, String> {
        let mut captures = Vec::with_capacity(changes.len());
        for change in changes {
            let expected_hash = change.before_hash.clone();
            let path = change.path.clone();
            let capture_root = root.to_path_buf();
            let run = context.run.run;
            let seat = context.fence().seat;
            let tool_round = context.tool_round;
            let fence = context.fence();
            let capture = self
                .store_call(move |store| {
                    store.capture_project_mutation_before(
                        capture_root,
                        project,
                        run,
                        seat,
                        tool_round,
                        &path,
                        fence,
                    )
                })
                .await;
            let capture = match capture {
                Ok(capture) => capture,
                Err(error) => {
                    self.discard_patch_captures(project, context, &captures)
                        .await;
                    return Err(match error {
                        crate::RuntimeError::Store(StoreError::ProjectMutationFileTooLarge) => {
                            "patch refused: an existing file is larger than the 8 MiB undo snapshot limit".into()
                        }
                        error => error.to_string(),
                    });
                }
            };
            if capture.observed_hash != expected_hash {
                captures.push(CapturedSnapshot {
                    path: change.path.clone(),
                    capture,
                });
                self.discard_patch_captures(project, context, &captures)
                    .await;
                return Err(format!(
                    "{} changed while the patch was being prepared",
                    change.path
                ));
            }
            if !capture.snapshot_available {
                captures.push(CapturedSnapshot {
                    path: change.path.clone(),
                    capture,
                });
                self.discard_patch_captures(project, context, &captures)
                    .await;
                return Err("patch refused because undo snapshot retention is unavailable".into());
            }
            captures.push(CapturedSnapshot {
                path: change.path.clone(),
                capture,
            });
        }
        Ok(captures)
    }

    async fn discard_patch_captures(
        &self,
        project: ProjectId,
        context: &ProjectMutationContext,
        captures: &[CapturedSnapshot],
    ) {
        for captured in captures.iter().filter(|item| item.capture.newly_captured) {
            let run = context.run.run;
            let seat = context.fence().seat;
            let tool_round = context.tool_round;
            let path = captured.path.clone();
            let fence = context.fence();
            let _ = self
                .store_call(move |store| {
                    store.discard_project_mutation_capture(
                        project, run, seat, tool_round, &path, fence,
                    )
                })
                .await;
        }
    }
}

async fn validate_project_patch(
    root: PathBuf,
    patch: String,
) -> Result<Vec<StreamPlannedFileChange>, ToolOutcome> {
    match tokio::task::spawn_blocking(move || {
        let root = fs::canonicalize(root).map_err(|_| ApplyPatchError::InvalidPath)?;
        plan_patch_with_after(
            &patch,
            |path| read_project_file(&root, path),
            spool_patch_after,
            |path, before, after| {
                Ok(StreamPlannedFileChange {
                    path,
                    before_hash: before.as_deref().map(ContentHash::sha256),
                    after: after.map(|planned| planned.content),
                })
            },
        )
    })
    .await
    {
        Ok(Ok(planned)) => Ok(planned),
        Ok(Err(error)) => Err(patch_error("invalid_patch", &error.to_string())),
        Err(_) => Err(patch_error(
            "patch_failed",
            "patch validation could not complete",
        )),
    }
}

async fn install_patch(
    root: &Path,
    planned: Vec<PlannedFileChange>,
    cancellation: CancellationToken,
) -> (Vec<PlannedFileChange>, Result<(), ToolOutcome>) {
    let root = root.to_path_buf();
    match tokio::task::spawn_blocking(move || {
        let result = apply_changes(&root, &planned, || cancellation.is_cancelled());
        (planned, result)
    })
    .await
    {
        Ok(done) => done,
        Err(_) => (
            Vec::new(),
            Err(patch_error(
                "patch_failed",
                "patch installation could not complete",
            )),
        ),
    }
}

fn patch_error(code: &str, message: &str) -> ToolOutcome {
    ToolOutcome::Error {
        code: code.to_owned(),
        message: message.to_owned(),
    }
}

fn display_paths(paths: &[ProjectRelativePath]) -> String {
    paths
        .iter()
        .map(ProjectRelativePath::as_str)
        .collect::<Vec<_>>()
        .join(", ")
}

/// Parses V4A operations and validates every change against an immutable view of the files.
/// Callers must not write anything until this function returns successfully.
#[cfg(test)]
pub(crate) fn validate_patch(
    patch_text: &str,
    read_file: impl FnMut(&ProjectRelativePath) -> Result<Option<Vec<u8>>, ApplyPatchError>,
) -> Result<Vec<PlannedFileChange>, ApplyPatchError> {
    plan_patch(patch_text, read_file, |path, before, after| {
        Ok(PlannedFileChange {
            path,
            before,
            after,
        })
    })
}

#[cfg(test)]
fn plan_patch<T>(
    patch_text: &str,
    read_file: impl FnMut(&ProjectRelativePath) -> Result<Option<Vec<u8>>, ApplyPatchError>,
    mut keep_change: impl FnMut(
        ProjectRelativePath,
        Option<Vec<u8>>,
        Option<Vec<u8>>,
    ) -> Result<T, ApplyPatchError>,
) -> Result<Vec<T>, ApplyPatchError> {
    plan_patch_with_after(
        patch_text,
        read_file,
        |operation, before| {
            let after = match operation {
                Operation::Add { lines, .. } => Some(join_added_lines(lines).into_bytes()),
                Operation::Update { hunks, .. } => Some(
                    apply_hunks(before.ok_or(ApplyPatchError::InvalidFileState)?, hunks)?
                        .into_bytes(),
                ),
                Operation::Delete { .. } => None,
            };
            Ok(after.map(|content| PlannedAfter {
                bytes: content.len() as u64,
                content,
            }))
        },
        |path, before, after| keep_change(path, before, after.map(|planned| planned.content)),
    )
}

fn plan_patch_with_after<T, U>(
    patch_text: &str,
    mut read_file: impl FnMut(&ProjectRelativePath) -> Result<Option<Vec<u8>>, ApplyPatchError>,
    mut build_after: impl FnMut(
        &Operation,
        Option<&[u8]>,
    ) -> Result<Option<PlannedAfter<T>>, ApplyPatchError>,
    mut keep_change: impl FnMut(
        ProjectRelativePath,
        Option<Vec<u8>>,
        Option<PlannedAfter<T>>,
    ) -> Result<U, ApplyPatchError>,
) -> Result<Vec<U>, ApplyPatchError> {
    if patch_text.len() as u64 > MAX_BEFORE_IMAGE_BYTES {
        return Err(ApplyPatchError::PatchTooLarge);
    }
    let operations = parse_patch(patch_text)?;
    let mut seen = BTreeSet::new();
    let mut changes = Vec::with_capacity(operations.len());

    for operation in operations {
        let path = match &operation {
            Operation::Add { path, .. }
            | Operation::Update { path, .. }
            | Operation::Delete { path } => path.clone(),
        };
        if !seen.insert(path.as_str().to_owned()) {
            return Err(ApplyPatchError::DuplicatePath);
        }
        let before = read_file(&path)?;
        match operation {
            Operation::Add { .. } if before.is_some() => {
                return Err(ApplyPatchError::InvalidFileState);
            }
            Operation::Update { .. } | Operation::Delete { .. } if before.is_none() => {
                return Err(ApplyPatchError::InvalidFileState);
            }
            _ => {}
        }
        let after = build_after(&operation, before.as_deref())?;
        if after
            .as_ref()
            .is_some_and(|planned| planned.bytes > MAX_BEFORE_IMAGE_BYTES)
        {
            return Err(ApplyPatchError::PatchTooLarge);
        }
        changes.push(keep_change(path, before, after)?);
    }
    Ok(changes)
}

fn spool_patch_after(
    operation: &Operation,
    before: Option<&[u8]>,
) -> Result<Option<PlannedAfter<File>>, ApplyPatchError> {
    if matches!(operation, Operation::Delete { .. }) {
        return Ok(None);
    }
    let mut spool = tempfile::tempfile().map_err(|_| ApplyPatchError::FilesystemFailure)?;
    let bytes = match operation {
        Operation::Add { lines, .. } => write_added_lines(lines, &mut spool)?,
        Operation::Update { hunks, .. } => write_hunks(
            before.ok_or(ApplyPatchError::InvalidFileState)?,
            hunks,
            &mut spool,
        )?,
        Operation::Delete { .. } => return Ok(None),
    };
    spool
        .seek(SeekFrom::Start(0))
        .map_err(|_| ApplyPatchError::FilesystemFailure)?;
    Ok(Some(PlannedAfter {
        content: spool,
        bytes,
    }))
}

fn parse_patch(patch_text: &str) -> Result<Vec<Operation>, ApplyPatchError> {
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

fn parse_path(raw: &str) -> Result<ProjectRelativePath, ApplyPatchError> {
    ProjectRelativePath::new(raw.to_owned()).map_err(|_| ApplyPatchError::InvalidPath)
}

fn is_operation_header(line: &str) -> bool {
    line.starts_with(ADD) || line.starts_with(UPDATE) || line.starts_with(DELETE)
}

#[cfg(test)]
fn apply_hunks(source: &[u8], hunks: &[Hunk]) -> Result<String, ApplyPatchError> {
    let mut result = Vec::new();
    write_hunks(source, hunks, &mut result)?;
    String::from_utf8(result).map_err(|_| ApplyPatchError::InvalidContext)
}

fn write_hunks(
    source: &[u8],
    hunks: &[Hunk],
    writer: &mut impl Write,
) -> Result<u64, ApplyPatchError> {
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

    let mut written = 0;
    for line in lines {
        write_patch_bytes(writer, line.text.as_bytes(), &mut written)?;
        write_patch_bytes(writer, line.ending.as_bytes(), &mut written)?;
    }
    Ok(written)
}

fn write_added_lines(lines: &[String], writer: &mut impl Write) -> Result<u64, ApplyPatchError> {
    let mut written = 0;
    for (index, line) in lines.iter().enumerate() {
        if index > 0 {
            write_patch_bytes(writer, b"\n", &mut written)?;
        }
        write_patch_bytes(writer, line.as_bytes(), &mut written)?;
    }
    if !lines.is_empty() {
        write_patch_bytes(writer, b"\n", &mut written)?;
    }
    Ok(written)
}

fn write_patch_bytes(
    writer: &mut impl Write,
    bytes: &[u8],
    written: &mut u64,
) -> Result<(), ApplyPatchError> {
    let next = written
        .checked_add(bytes.len() as u64)
        .filter(|size| *size <= MAX_BEFORE_IMAGE_BYTES)
        .ok_or(ApplyPatchError::PatchTooLarge)?;
    writer
        .write_all(bytes)
        .map_err(|_| ApplyPatchError::FilesystemFailure)?;
    *written = next;
    Ok(())
}

fn split_source_lines(source: &str) -> (Vec<SourceLine>, &'static str) {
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

#[cfg(test)]
fn join_added_lines(lines: &[String]) -> String {
    if lines.is_empty() {
        String::new()
    } else {
        format!("{}\n", lines.join("\n"))
    }
}

fn read_project_file(
    root: &Path,
    path: &ProjectRelativePath,
) -> Result<Option<Vec<u8>>, ApplyPatchError> {
    let target = checked_target(root, path)?;
    let metadata = match fs::symlink_metadata(&target) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(ApplyPatchError::FilesystemFailure),
    };
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err(ApplyPatchError::InvalidPath);
    }
    if metadata.len() > MAX_BEFORE_IMAGE_BYTES {
        return Err(ApplyPatchError::BeforeImageTooLarge);
    }
    let mut bytes = Vec::new();
    File::open(target)
        .and_then(|file| {
            file.take(MAX_BEFORE_IMAGE_BYTES + 1)
                .read_to_end(&mut bytes)
        })
        .map_err(|_| ApplyPatchError::FilesystemFailure)?;
    if bytes.len() as u64 > MAX_BEFORE_IMAGE_BYTES {
        return Err(ApplyPatchError::BeforeImageTooLarge);
    }
    Ok(Some(bytes))
}

fn checked_target(root: &Path, path: &ProjectRelativePath) -> Result<PathBuf, ApplyPatchError> {
    let root = fs::canonicalize(root).map_err(|_| ApplyPatchError::InvalidPath)?;
    let mut target = root.clone();
    let components = path.as_str().split('/').collect::<Vec<_>>();
    for (index, component) in components.iter().enumerate() {
        target.push(component);
        match fs::symlink_metadata(&target) {
            Ok(metadata) if metadata.file_type().is_symlink() => {
                return Err(ApplyPatchError::InvalidPath);
            }
            Ok(metadata) if index + 1 < components.len() && !metadata.is_dir() => {
                return Err(ApplyPatchError::InvalidPath);
            }
            Ok(metadata) if index + 1 == components.len() && !metadata.is_file() => {
                return Err(ApplyPatchError::InvalidPath);
            }
            Ok(_) => {}
            Err(error)
                if error.kind() == std::io::ErrorKind::NotFound
                    && index + 1 == components.len() =>
            {
                return Ok(target);
            }
            Err(error)
                if error.kind() == std::io::ErrorKind::NotFound && index + 1 < components.len() =>
            {
                return Err(ApplyPatchError::MissingParentDirectory);
            }
            Err(_) => return Err(ApplyPatchError::InvalidPath),
        }
    }
    let resolved = fs::canonicalize(&target).map_err(|_| ApplyPatchError::InvalidPath)?;
    if !resolved.starts_with(&root) {
        return Err(ApplyPatchError::InvalidPath);
    }
    Ok(resolved)
}

/// Writes each change in order, stopping at cancellation or the first failure and
/// restoring the before-image of everything touched.
fn apply_changes(
    root: &Path,
    changes: &[PlannedFileChange],
    cancelled: impl Fn() -> bool,
) -> Result<(), ToolOutcome> {
    for (index, change) in changes.iter().enumerate() {
        let was_cancelled = cancelled();
        if !was_cancelled && install_one(root, change).is_ok() {
            continue;
        }
        let failed = rollback(root, &changes[..=index]);
        let reason = if was_cancelled {
            "patch was cancelled".to_owned()
        } else {
            format!("install failed at {}", change.path)
        };
        return Err(if !failed.is_empty() {
            patch_error(
                "patch_rollback",
                &format!(
                    "{reason}; rollback could not restore: {}",
                    display_paths(&failed)
                ),
            )
        } else if was_cancelled {
            patch_error(
                "cancelled",
                "patch was cancelled and all changed files were restored",
            )
        } else {
            patch_error(
                "patch_install_failed",
                &format!("{reason}; earlier files were restored"),
            )
        });
    }
    Ok(())
}

fn install_one(root: &Path, change: &PlannedFileChange) -> Result<(), ()> {
    let target = checked_target(root, &change.path).map_err(|_| ())?;
    if read_project_file(root, &change.path).map_err(|_| ())? != change.before {
        return Err(());
    }
    write_state(&target, change.after.as_deref())
}

fn write_state(target: &Path, bytes: Option<&[u8]>) -> Result<(), ()> {
    match bytes {
        Some(bytes) => fs::write(target, bytes),
        None => fs::remove_file(target),
    }
    .map_err(|_| ())
}

/// Restores before-images in reverse order and returns the paths that could not be restored.
fn rollback(root: &Path, changes: &[PlannedFileChange]) -> Vec<ProjectRelativePath> {
    changes
        .iter()
        .rev()
        .filter(|change| {
            let restored = checked_target(root, &change.path)
                .ok()
                .zip(read_project_file(root, &change.path).ok())
                .is_some_and(|(target, current)| {
                    current == change.before
                        || (current == change.after
                            && write_state(&target, change.before.as_deref()).is_ok())
                });
            !restored
        })
        .map(|change| change.path.clone())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{
        ApplyPatchError, MAX_BEFORE_IMAGE_BYTES, PlannedFileChange, apply_changes,
        read_project_file, restore_project_mutation_snapshots, validate_patch,
    };
    use hull_core::{ContentHash, ProjectId, ProjectRelativePath, RunId, SeatId};
    use hull_store::{ProjectMutationSnapshot, ProjectMutationSnapshotState};
    use std::collections::BTreeMap;
    use tempfile::TempDir;

    fn path(value: &str) -> ProjectRelativePath {
        ProjectRelativePath::new(value.to_owned()).unwrap()
    }

    #[tokio::test]
    async fn undo_restores_clean_paths_and_reports_conflicts_per_path() {
        let temporary = TempDir::new().unwrap();
        let root = temporary.path().join("project");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("clean.txt"), b"after").unwrap();
        std::fs::write(root.join("conflict.txt"), b"later user edit").unwrap();
        std::fs::write(root.join("created.txt"), b"created").unwrap();
        let root_identity = std::fs::canonicalize(&root)
            .unwrap()
            .to_string_lossy()
            .into_owned();
        let project = ProjectId::new();
        let seat = SeatId::new();
        let run = RunId::new();
        let snapshot =
            |name: &str, before: Option<&[u8]>, after: Option<&[u8]>| ProjectMutationSnapshot {
                project,
                seat,
                run,
                tool_round: 1,
                root_identity: root_identity.clone(),
                path: path(name),
                before_exists: before.is_some(),
                before_bytes: before.map(<[u8]>::to_vec),
                before_hash: before.map(ContentHash::sha256),
                after_hash: after.map(ContentHash::sha256),
                state: ProjectMutationSnapshotState::Installed,
            };
        let mut other_root = snapshot("other-root.txt", Some(b"before"), Some(b"after"));
        other_root.root_identity = "another-project-folder".to_owned();
        let snapshots = vec![
            snapshot("clean.txt", Some(b"before"), Some(b"after")),
            snapshot("conflict.txt", Some(b"old"), Some(b"written")),
            snapshot("created.txt", None, Some(b"created")),
            snapshot("deleted.txt", Some(b"deleted before"), None),
            other_root,
        ];

        let report = restore_project_mutation_snapshots(root.clone(), snapshots)
            .await
            .unwrap();

        assert_eq!(report.restored_paths.len(), 3);
        assert_eq!(report.conflicts.len(), 2);
        assert_eq!(report.conflicts[0].path, path("conflict.txt"));
        assert_eq!(
            report.conflicts[0].reason,
            "file changed since this undo was saved"
        );
        assert_eq!(report.conflicts[1].path, path("other-root.txt"));
        assert_eq!(
            report.conflicts[1].reason,
            "project folder changed since this undo was saved"
        );
        assert_eq!(std::fs::read(root.join("clean.txt")).unwrap(), b"before");
        assert_eq!(
            std::fs::read(root.join("conflict.txt")).unwrap(),
            b"later user edit"
        );
        assert!(!root.join("created.txt").exists());
        assert_eq!(
            std::fs::read(root.join("deleted.txt")).unwrap(),
            b"deleted before"
        );
    }

    #[test]
    fn validates_all_files_before_returning_any_changes() {
        let files = BTreeMap::from([
            ("a.txt".to_owned(), b"alpha\nbeta\n".to_vec()),
            ("b.txt".to_owned(), b"one\ntwo\n".to_vec()),
        ]);
        let patch = "*** Begin Patch\n*** Update File: a.txt\n@@\n alpha\n-beta\n+BETA\n*** Update File: b.txt\n@@\n missing\n+replacement\n*** End Patch";

        let result = validate_patch(patch, |file| Ok(files.get(file.as_str()).cloned()));

        assert_eq!(result, Err(ApplyPatchError::InvalidContext));
        assert_eq!(files["a.txt"], b"alpha\nbeta\n");
    }

    #[test]
    fn applies_context_hunks_and_preserves_crlf_and_final_newline() {
        let original = b"first\r\nsecond\r\nthird\r\n".to_vec();
        let patch = "*** Begin Patch\n*** Update File: note.txt\n@@\n second\n-third\n+THIRD\n*** End Patch";

        let changes = validate_patch(patch, |_| Ok(Some(original.clone()))).unwrap();

        assert_eq!(
            changes,
            vec![PlannedFileChange {
                path: path("note.txt"),
                before: Some(original),
                after: Some(b"first\r\nsecond\r\nTHIRD\r\n".to_vec()),
            }]
        );
    }

    #[test]
    fn updating_a_hunk_preserves_each_context_lines_original_ending() {
        let original = b"first\r\nsecond\nthird\r\n".to_vec();
        let patch = "*** Begin Patch\n*** Update File: note.txt\n@@\n first\n-second\n+changed\n third\n*** End Patch";

        let changes = validate_patch(patch, |_| Ok(Some(original.clone()))).unwrap();

        assert_eq!(
            changes[0].after.as_deref(),
            Some(&b"first\r\nchanged\nthird\r\n"[..])
        );
    }

    #[test]
    fn section_context_selects_the_intended_hunk_and_keeps_mixed_endings() {
        let original =
            b"fn first() {\r\n  target\n}\r\nfn second() {\r\n  target\r\n}\r\n".to_vec();
        let patch = "*** Begin Patch\n*** Update File: note.txt\n@@ fn second() {\n-  target\n+  changed\n*** End Patch";

        let changes = validate_patch(patch, |_| Ok(Some(original.clone()))).unwrap();

        assert_eq!(
            changes[0].after.as_deref(),
            Some(&b"fn first() {\r\n  target\n}\r\nfn second() {\r\n  changed\r\n}\r\n"[..])
        );
    }

    #[test]
    fn adds_and_deletes_files_and_rejects_duplicate_paths() {
        let add = "*** Begin Patch\n*** Add File: new.txt\n+hello\n*** End Patch";
        let added = validate_patch(add, |_| Ok(None)).unwrap();
        assert_eq!(added[0].after.as_deref(), Some(&b"hello\n"[..]));

        let delete = "*** Begin Patch\n*** Delete File: old.txt\n*** End Patch";
        let deleted = validate_patch(delete, |_| Ok(Some(b"old\n".to_vec()))).unwrap();
        assert!(deleted[0].after.is_none());

        let duplicate =
            "*** Begin Patch\n*** Delete File: old.txt\n*** Delete File: old.txt\n*** End Patch";
        assert_eq!(
            validate_patch(duplicate, |_| Ok(Some(b"old\n".to_vec()))),
            Err(ApplyPatchError::DuplicatePath)
        );
    }

    #[test]
    fn patch_rejects_paths_outside_the_project_root() {
        let patch = "*** Begin Patch\n*** Add File: ../outside.txt\n+blocked\n*** End Patch";

        assert_eq!(
            validate_patch(patch, |_| panic!(
                "invalid paths must be rejected before file reads"
            )),
            Err(ApplyPatchError::InvalidPath)
        );
    }

    #[test]
    fn add_to_missing_parent_reports_the_missing_directory() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        let patch = "*** Begin Patch\n*** Add File: new/nested/file.txt\n+content\n*** End Patch";

        let error = validate_patch(patch, |path| read_project_file(root, path)).unwrap_err();

        assert_eq!(
            error,
            ApplyPatchError::MissingParentDirectory,
            "nested Add failures should explain that the parent directory is absent"
        );
        assert_eq!(
            error.to_string(),
            "patch target's parent directory does not exist"
        );
    }

    #[cfg(unix)]
    #[test]
    fn project_file_reads_reject_symlink_targets() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("project");
        std::fs::create_dir(&root).unwrap();
        let outside = directory.path().join("outside.txt");
        std::fs::write(&outside, b"outside\n").unwrap();
        std::os::unix::fs::symlink(&outside, root.join("linked.txt")).unwrap();

        assert_eq!(
            read_project_file(&root, &path("linked.txt")),
            Err(ApplyPatchError::InvalidPath)
        );
    }

    #[test]
    fn patch_size_limit_is_checked_before_reading_any_file() {
        let patch = "x".repeat(usize::try_from(MAX_BEFORE_IMAGE_BYTES).unwrap() + 1);
        let mut attempted_read = false;

        assert_eq!(
            validate_patch(&patch, |_| {
                attempted_read = true;
                Ok(None)
            }),
            Err(ApplyPatchError::PatchTooLarge)
        );
        assert!(!attempted_read);
    }

    #[test]
    fn third_file_install_failure_restores_the_first_two_files() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        std::fs::write(root.join("one.txt"), b"before one\n").unwrap();
        std::fs::write(root.join("two.txt"), b"before two\n").unwrap();
        std::fs::write(root.join("three.txt"), b"before three\n").unwrap();
        let files = BTreeMap::from([
            ("one.txt".to_owned(), b"before one\n".to_vec()),
            ("two.txt".to_owned(), b"before two\n".to_vec()),
            ("three.txt".to_owned(), b"before three\n".to_vec()),
        ]);
        let patch = "*** Begin Patch\n*** Update File: one.txt\n@@\n-before one\n+after one\n*** Update File: two.txt\n@@\n-before two\n+after two\n*** Update File: three.txt\n@@\n-before three\n+after three\n*** End Patch";
        let changes = validate_patch(patch, |path| Ok(files.get(path.as_str()).cloned())).unwrap();
        std::fs::write(root.join("three.txt"), b"edited elsewhere\n").unwrap();

        let result = apply_changes(root, &changes, || false);

        assert!(result.is_err());
        assert_eq!(
            std::fs::read(root.join("one.txt")).unwrap(),
            b"before one\n"
        );
        assert_eq!(
            std::fs::read(root.join("two.txt")).unwrap(),
            b"before two\n"
        );
        assert_eq!(
            std::fs::read(root.join("three.txt")).unwrap(),
            b"edited elsewhere\n"
        );
    }

    #[test]
    fn cancellation_stops_before_the_next_file_and_restores_earlier_ones() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        std::fs::write(root.join("one.txt"), b"before one\n").unwrap();
        std::fs::write(root.join("two.txt"), b"before two\n").unwrap();
        let files = BTreeMap::from([
            ("one.txt".to_owned(), b"before one\n".to_vec()),
            ("two.txt".to_owned(), b"before two\n".to_vec()),
        ]);
        let patch = "*** Begin Patch\n*** Update File: one.txt\n@@\n-before one\n+after one\n*** Update File: two.txt\n@@\n-before two\n+after two\n*** End Patch";
        let changes = validate_patch(patch, |path| Ok(files.get(path.as_str()).cloned())).unwrap();
        let calls = std::cell::Cell::new(0);

        let result = apply_changes(root, &changes, || {
            calls.set(calls.get() + 1);
            calls.get() == 2
        });

        assert!(result.is_err());
        assert_eq!(
            std::fs::read(root.join("one.txt")).unwrap(),
            b"before one\n"
        );
        assert_eq!(
            std::fs::read(root.join("two.txt")).unwrap(),
            b"before two\n"
        );
    }
}
