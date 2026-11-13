use std::{
    collections::{BTreeSet, HashMap},
    fs::{self, File},
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
};

use hull_core::ProjectRelativePath;
use thiserror::Error;

use crate::{
    Runtime, project_file_write::atomic_replace_project_file,
    project_mutation::ProjectMutationContext,
};
use hull_core::{ContentBlock, ContentHash, ProjectId, ToolCall, ToolOutcome};
use hull_store::{
    ProjectFileWriteError, ProjectMutationAfterImage, ProjectMutationCapture, StoreError,
};
use tokio_util::sync::CancellationToken;

const BEGIN: &str = "*** Begin Patch";
const END: &str = "*** End Patch";
const ADD: &str = "*** Add File: ";
const UPDATE: &str = "*** Update File: ";
const DELETE: &str = "*** Delete File: ";
const END_OF_FILE: &str = "*** End of File";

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
    #[error("project files could not be staged safely")]
    FilesystemFailure,
    #[error("project file changed since it was read")]
    StaleRead,
    #[error("patch extends outside the observed file page")]
    OutsideReadPage,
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

pub(crate) fn restore_project_mutation_snapshots(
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
        apply_changes(&root, &planned, || false)
            .map(|_| ())
            .map_err(|outcome| match outcome {
                ToolOutcome::Error { message, .. } => message,
                ToolOutcome::Denied { reason } => reason,
                ToolOutcome::Cancelled => "undo was cancelled".to_owned(),
                ToolOutcome::Success { .. } => "undo did not complete".to_owned(),
            })?;
        paths
    };
    Ok(SnapshotRestoreReport {
        restored_paths,
        already_restored_paths,
        conflicts,
    })
}

impl Runtime {
    #[expect(
        clippy::too_many_lines,
        reason = "Patch validation and the ordered application of file mutations share one transaction."
    )]
    pub(crate) async fn apply_project_patch(
        &self,
        project: ProjectId,
        root: PathBuf,
        context: &ProjectMutationContext,
        call: &ToolCall,
        cancellation: CancellationToken,
    ) -> ToolOutcome {
        if context.run.project() != Some(project) {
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
        let operations = match parse_patch(patch) {
            Ok(operations) => operations,
            Err(error) => return patch_error("invalid_patch", &error.to_string()),
        };
        let mut receipts = HashMap::new();
        for operation in &operations {
            let path = match operation {
                Operation::Add { .. } => continue,
                Operation::Update { path, .. } | Operation::Delete { path } => path,
            };
            let Some(receipt) = crate::project_edit::take_read_receipt(
                self,
                project,
                context.run.owner,
                context.run.run,
                context.tool_round,
                path.as_str(),
            ) else {
                return patch_error("read_required", &format!("read {path} before patching it"));
            };
            if matches!(operation, Operation::Delete { .. }) && receipt.page_range.is_some() {
                return patch_error(
                    "read_required",
                    &format!("read all of {path} before deleting it"),
                );
            }
            receipts.insert(path.clone(), receipt);
        }
        let planned = match validate_project_patch(root.clone(), patch.to_owned(), receipts).await {
            Ok(planned) => planned,
            Err(error) => return error,
        };
        if cancellation.is_cancelled() {
            return patch_error("cancelled", "patch was cancelled before any files changed");
        }

        let admission = self.project_write_lock(project).await;
        for change in &planned {
            crate::project_edit::invalidate_read(
                self,
                project,
                context.run.owner,
                context.run.run,
                change.path.as_str(),
            );
        }
        let context = context.clone();
        let result = self.inner.store_workers.call(self.inner.store.clone(), move |store| {
            let _admission = admission;
            if cancellation.is_cancelled() {
                return Ok(patch_error("cancelled", "patch was cancelled before installation"));
            }
            let captures = match capture_patch_snapshots(&store, project, &root, &context, &planned) {
                Ok(captures) => captures,
                Err(error) => return Ok(patch_error("snapshot_failed", &error)),
            };
            let planned_count = planned.len();
            let mut applied = Vec::with_capacity(planned_count);
            let mut undo_unavailable = false;
            for (index, change) in planned.into_iter().enumerate() {
                let remaining = captures.get(index..).unwrap_or_default();
                if cancellation.is_cancelled() {
                    discard_patch_captures(&store, project, &context, remaining);
                    return Ok(patch_error("cancelled", &partial_patch_message("patch was cancelled", &applied)));
                }
                let installed = atomic_replace_project_file(&root, &change.path, change.before_hash.as_ref(), change.after);
                let after_hash = match installed {
                    Ok(hash) => hash,
                    Err(ProjectFileWriteError::Conflict) => {
                        discard_patch_captures(&store, project, &context, remaining);
                        return Ok(patch_error("patch_conflict", &partial_patch_message(&format!("{} changed before installation", change.path), &applied)));
                    }
                    Err(ProjectFileWriteError::InvalidPath) => {
                        discard_patch_captures(&store, project, &context, remaining);
                        return Ok(patch_error("patch_install_failed", &partial_patch_message(&format!("invalid path {}", change.path), &applied)));
                    }
                    Err(ProjectFileWriteError::Io) => {
                        discard_patch_captures(&store, project, &context, captures.get(index.saturating_add(1)..).unwrap_or_default());
                        return Ok(patch_error("outcome_unknown", &format!("installation of {} may have occurred; inspect the file before retrying. Confirmed installed files: {}", change.path, confirmed_patch_paths(&applied))));
                    }
                };
                applied.push(change.path.clone());
                let completed_image = ProjectMutationAfterImage { path: change.path.clone(), after_hash };
                let run = context.run.run;
                let seat = context.run.owner;
                let tool_round = context.tool_round;
                let Some(capture) = captures.get(index).map(|entry| &entry.capture) else {
                    return Ok(patch_error("outcome_unknown", "patch capture disappeared; inspect the files before retrying"));
                };
                let completion = if capture.snapshot_available && !undo_unavailable {
                    store.complete_project_mutation_snapshots(project, run, seat, tool_round, std::slice::from_ref(&completed_image))
                } else if capture.undo_unavailable_on_install && !undo_unavailable {
                    store.mark_project_mutation_undo_unavailable(project, run, seat, tool_round)
                } else { Ok(()) };
                if completion.is_err() {
                    tracing::warn!(%project, %run, "could not complete project mutation snapshot");
                    discard_patch_captures(&store, project, &context, captures.get(index.saturating_add(1)..).unwrap_or_default());
                    return Ok(patch_error("outcome_unknown", &format!("{} changed, but its undo snapshot could not be completed; inspect the files before retrying. Confirmed installed files: {}", change.path, confirmed_patch_paths(&applied))));
                }
                undo_unavailable |= capture.undo_unavailable_on_install || !capture.snapshot_available;
            }
            Ok(ToolOutcome::Success { content: vec![ContentBlock::Text { text: if undo_unavailable {
                format!("Applied patch to {planned_count} project files. Undo is unavailable for this tool round because a complete before-image was not retained.")
            } else { format!("Applied patch to {planned_count} project files.") } }] })
        }).await;
        result.unwrap_or_else(|_| {
            patch_error(
                "outcome_unknown",
                "patch outcome is unknown; inspect all affected files before retrying",
            )
        })
    }
}

fn capture_patch_snapshots(
    store: &hull_store::Store,
    project: ProjectId,
    root: &Path,
    context: &ProjectMutationContext,
    changes: &[StreamPlannedFileChange],
) -> Result<Vec<CapturedSnapshot>, String> {
    let mut captures = Vec::with_capacity(changes.len());
    for change in changes {
        let capture = match store.capture_project_mutation_before(
            root,
            project,
            context.run.run,
            context.run.owner,
            context.tool_round,
            &change.path,
        ) {
            Ok(capture) => capture,
            Err(error) => {
                discard_patch_captures(store, project, context, &captures);
                return Err(match error {
                    StoreError::ProjectMutationFileTooLarge => {
                        "undo snapshot could not be captured for an existing file".into()
                    }
                    error => error.to_string(),
                });
            }
        };
        if capture.observed_hash != change.before_hash {
            captures.push(CapturedSnapshot {
                path: change.path.clone(),
                capture,
            });
            discard_patch_captures(store, project, context, &captures);
            return Err(format!(
                "{} changed while the patch was being prepared",
                change.path
            ));
        }
        captures.push(CapturedSnapshot {
            path: change.path.clone(),
            capture,
        });
    }
    Ok(captures)
}

fn discard_patch_captures(
    store: &hull_store::Store,
    project: ProjectId,
    context: &ProjectMutationContext,
    captures: &[CapturedSnapshot],
) {
    for captured in captures.iter().filter(|item| item.capture.newly_captured) {
        if store
            .discard_project_mutation_capture(
                project,
                context.run.run,
                context.run.owner,
                context.tool_round,
                &captured.path,
            )
            .is_err()
        {
            tracing::warn!(%project, run = %context.run.run, "could not discard project mutation capture");
        }
    }
}

async fn validate_project_patch(
    root: PathBuf,
    patch: String,
    receipts: HashMap<ProjectRelativePath, crate::project_edit::ReadReceipt>,
) -> Result<Vec<StreamPlannedFileChange>, ToolOutcome> {
    match tokio::task::spawn_blocking(move || {
        let root = fs::canonicalize(root).map_err(|_| ApplyPatchError::InvalidPath)?;
        plan_patch_with_after(
            &patch,
            |path| read_project_file(&root, path),
            |operation, before| {
                match operation {
                    Operation::Update { path, hunks } => {
                        let receipt = receipts.get(path).ok_or(ApplyPatchError::InvalidContext)?;
                        let source = before.ok_or(ApplyPatchError::InvalidFileState)?;
                        if ContentHash::sha256(source) != receipt.hash {
                            return Err(ApplyPatchError::StaleRead);
                        }
                        if let Some(range) = &receipt.page_range {
                            validate_hunks_in_page(source, hunks, range)?;
                        }
                    }
                    Operation::Delete { path } => {
                        let receipt = receipts.get(path).ok_or(ApplyPatchError::InvalidContext)?;
                        if before.map(ContentHash::sha256).as_ref() != Some(&receipt.hash) {
                            return Err(ApplyPatchError::StaleRead);
                        }
                    }
                    Operation::Add { .. } => {}
                }
                spool_patch_after(operation, before)
            },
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
        Ok(Err(ApplyPatchError::StaleRead)) => Err(patch_error(
            "file_changed",
            "project file changed since it was read; read it again",
        )),
        Ok(Err(ApplyPatchError::OutsideReadPage)) => Err(patch_error(
            "read_required",
            "read the page containing each patch hunk before editing it",
        )),
        Ok(Err(error)) => Err(patch_error("invalid_patch", &error.to_string())),
        Err(_) => Err(patch_error(
            "patch_failed",
            "patch validation could not complete",
        )),
    }
}

fn validate_hunks_in_page(
    source: &[u8],
    hunks: &[parse::Hunk],
    range: &std::ops::Range<u64>,
) -> Result<(), ApplyPatchError> {
    if hunks.iter().any(|hunk| {
        !hunk.lines.iter().any(|line| {
            matches!(
                line,
                parse::HunkLine::Context(_) | parse::HunkLine::Remove(_)
            )
        })
    }) {
        return Err(ApplyPatchError::OutsideReadPage);
    }
    let start = usize::try_from(range.start).map_err(|_| ApplyPatchError::OutsideReadPage)?;
    let end = usize::try_from(range.end).map_err(|_| ApplyPatchError::OutsideReadPage)?;
    let mut page = source
        .get(start..end)
        .ok_or(ApplyPatchError::OutsideReadPage)?;
    if start > 0 && source.get(start - 1) != Some(&b'\n') {
        let boundary = page
            .iter()
            .position(|byte| *byte == b'\n')
            .ok_or(ApplyPatchError::OutsideReadPage)?;
        page = page
            .get(boundary + 1..)
            .ok_or(ApplyPatchError::OutsideReadPage)?;
    }
    if end < source.len() && page.last() != Some(&b'\n') {
        let boundary = page
            .iter()
            .rposition(|byte| *byte == b'\n')
            .ok_or(ApplyPatchError::OutsideReadPage)?;
        page = page
            .get(..=boundary)
            .ok_or(ApplyPatchError::OutsideReadPage)?;
    }
    write_hunks(page, hunks, &mut std::io::sink()).map_err(|_| ApplyPatchError::OutsideReadPage)
}

fn patch_error(code: &str, message: &str) -> ToolOutcome {
    ToolOutcome::Error {
        code: code.to_owned(),
        message: message.to_owned(),
    }
}

fn confirmed_patch_paths(applied: &[ProjectRelativePath]) -> String {
    if applied.is_empty() {
        "none".to_owned()
    } else {
        applied
            .iter()
            .map(ProjectRelativePath::as_str)
            .collect::<Vec<_>>()
            .join(", ")
    }
}

fn partial_patch_message(reason: &str, applied: &[ProjectRelativePath]) -> String {
    if applied.is_empty() {
        format!("{reason}; no files changed")
    } else {
        format!(
            "{reason}; files changed before stopping: {}. Files not listed here were not installed; inspect the changed files before retrying",
            applied
                .iter()
                .map(ProjectRelativePath::as_str)
                .collect::<Vec<_>>()
                .join(", ")
        )
    }
}

/// Parses V4A operations and validates every change against an immutable view of the files.
/// Callers must not write anything until this function returns successfully.
#[cfg(test)]
pub(crate) fn validate_patch(
    patch_text: &str,
    read_file: impl FnMut(&ProjectRelativePath) -> Result<Option<Vec<u8>>, ApplyPatchError>,
) -> Result<Vec<PlannedFileChange>, ApplyPatchError> {
    plan_patch_with_after(
        patch_text,
        read_file,
        spool_patch_after,
        |path, before, after| {
            let after = after
                .map(|planned| -> Result<Vec<u8>, ApplyPatchError> {
                    let mut content = Vec::new();
                    let mut file = planned.content;
                    file.read_to_end(&mut content)
                        .map_err(|_| ApplyPatchError::FilesystemFailure)?;
                    Ok(content)
                })
                .transpose()?;
            Ok(PlannedFileChange {
                path,
                before,
                after,
            })
        },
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
    match operation {
        Operation::Add { lines, .. } => write_added_lines(lines, &mut spool)?,
        Operation::Update { hunks, .. } => write_hunks(
            before.ok_or(ApplyPatchError::InvalidFileState)?,
            hunks,
            &mut spool,
        )?,
        Operation::Delete { .. } => return Ok(None),
    }
    spool
        .seek(SeekFrom::Start(0))
        .map_err(|_| ApplyPatchError::FilesystemFailure)?;
    Ok(Some(PlannedAfter { content: spool }))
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
    let mut bytes = Vec::new();
    File::open(target)
        .and_then(|mut file| file.read_to_end(&mut bytes))
        .map_err(|_| ApplyPatchError::FilesystemFailure)?;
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

fn apply_changes(
    root: &Path,
    changes: &[PlannedFileChange],
    cancelled: impl Fn() -> bool,
) -> Result<Vec<ProjectRelativePath>, ToolOutcome> {
    let mut applied = Vec::with_capacity(changes.len());
    for change in changes {
        if cancelled() {
            return Err(patch_error(
                "cancelled",
                &partial_patch_message("patch was cancelled", &applied),
            ));
        }
        let expected_hash = change.before.as_deref().map(ContentHash::sha256);
        match atomic_replace_project_file(
            root,
            &change.path,
            expected_hash.as_ref(),
            change.after.as_deref().map(std::io::Cursor::new),
        ) {
            Ok(_) => applied.push(change.path.clone()),
            Err(ProjectFileWriteError::Conflict) => {
                return Err(patch_error(
                    "patch_conflict",
                    &partial_patch_message(
                        &format!(
                            "project file changed before {} could be installed",
                            change.path
                        ),
                        &applied,
                    ),
                ));
            }
            Err(ProjectFileWriteError::InvalidPath | ProjectFileWriteError::Io) => {
                return Err(patch_error(
                    "patch_install_failed",
                    &partial_patch_message(
                        &format!("installation stopped at {}", change.path),
                        &applied,
                    ),
                ));
            }
        }
    }
    Ok(applied)
}

mod parse;
mod write;
use parse::{Operation, parse_patch};
use write::{write_added_lines, write_hunks};

#[cfg(test)]
mod tests;
