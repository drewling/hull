use std::{
    collections::{BTreeSet, HashMap},
    fs::{self, File},
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
};

use thiserror::Error;

use crate::{
    Runtime, project_file_write::atomic_replace_project_file,
    project_mutation::ProjectMutationContext,
};
use hull_core::{ContentBlock, ContentHash, ProjectId, ToolCall, ToolOutcome};
use hull_store::{
    ProjectFileWriteError, ProjectMutationAfterImage, ProjectMutationCapture,
    ProjectMutationTarget, StoreError,
};
use tokio_util::sync::CancellationToken;

const BEGIN: &str = "*** Begin Patch";
const END: &str = "*** End Patch";
const ADD: &str = "*** Add File: ";
const UPDATE: &str = "*** Update File: ";
const DELETE: &str = "*** Delete File: ";
const END_OF_FILE: &str = "*** End of File";

#[cfg(test)]
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct PlannedFileChange {
    pub(crate) path: String,
    pub(crate) before: Option<Vec<u8>>,
    pub(crate) after: Option<Vec<u8>>,
}

struct StreamPlannedFileChange {
    path: String,
    target: ProjectMutationTarget,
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
    capture: ProjectMutationCapture,
}

struct PlannedRestore {
    path: String,
    target: ProjectMutationTarget,
    expected_hash: Option<ContentHash>,
    before_bytes: Option<Vec<u8>>,
}

pub(crate) struct SnapshotRestoreReport {
    pub(crate) restored_paths: Vec<String>,
    pub(crate) already_restored_paths: Vec<String>,
    pub(crate) conflicts: Vec<super::project_undo::ProjectUndoConflict>,
}

pub(crate) fn restore_project_mutation_snapshots(
    root: &Path,
    snapshots: Vec<hull_store::ProjectMutationSnapshot>,
) -> Result<SnapshotRestoreReport, String> {
    hull_store::validate_project_root(root).map_err(|_| "invalid project root".to_owned())?;
    let root_identity = root.to_string_lossy().into_owned();
    let mut planned = Vec::new();
    let mut already_restored_paths = Vec::new();
    let mut conflicts = Vec::new();

    for snapshot in snapshots {
        if snapshot.state != hull_store::ProjectMutationSnapshotState::Installed {
            continue;
        }
        let display_path = snapshot.path.clone();
        match plan_snapshot_restore(root, &root_identity, snapshot) {
            Ok(Some(restore)) => planned.push(restore),
            Ok(None) => already_restored_paths.push(display_path),
            Err(conflict) => conflicts.push(conflict),
        }
    }

    let mut restored_paths = Vec::new();
    for restore in planned {
        let after = restore.before_bytes.map(std::io::Cursor::new);
        match atomic_replace_project_file(&restore.target, restore.expected_hash.as_ref(), after) {
            Ok(_) => restored_paths.push(restore.path),
            Err(_) => conflicts.push(super::project_undo::ProjectUndoConflict {
                path: restore.path,
                reason: "file changed or could not be restored".to_owned(),
            }),
        }
    }
    Ok(SnapshotRestoreReport {
        restored_paths,
        already_restored_paths,
        conflicts,
    })
}

fn resolve_snapshot_target(
    root: &Path,
    snapshot: &hull_store::ProjectMutationSnapshot,
) -> Result<ProjectMutationTarget, &'static str> {
    if let Some(identity) = snapshot.identity.clone() {
        return Ok(ProjectMutationTarget {
            absolute_path: snapshot.absolute_path.clone(),
            display_path: snapshot.path.clone(),
            identity,
        });
    }
    let Some(relative) = snapshot.recorded_relative_path.as_ref() else {
        return Err("undo target record is invalid");
    };
    crate::project_file_write::resolve_project_mutation_target(root, relative.as_str(), false)
        .map_err(|_| "path is unsafe or cannot be resolved")
}

fn plan_snapshot_restore(
    root: &Path,
    root_identity: &str,
    snapshot: hull_store::ProjectMutationSnapshot,
) -> Result<Option<PlannedRestore>, super::project_undo::ProjectUndoConflict> {
    let conflict = |reason: &str| super::project_undo::ProjectUndoConflict {
        path: snapshot.path.clone(),
        reason: reason.to_owned(),
    };
    if snapshot.root_identity != root_identity {
        return Err(conflict("project folder changed since this undo was saved"));
    }
    let target = resolve_snapshot_target(root, &snapshot).map_err(conflict)?;
    let current = read_project_target(&target).map_err(|_| conflict("path cannot be read"))?;
    let current_hash = current.as_deref().map(ContentHash::sha256);
    if current_hash == snapshot.before_hash {
        return Ok(None);
    }
    if current_hash != snapshot.after_hash {
        return Err(conflict("file changed since this undo was saved"));
    }
    Ok(Some(PlannedRestore {
        path: snapshot.path,
        target,
        expected_hash: snapshot.after_hash,
        before_bytes: snapshot.before_bytes,
    }))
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
                path,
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

        let mutation_lock = self.inner.project_mutation_lock.clone();
        for change in &planned {
            crate::project_edit::invalidate_read(
                self,
                project,
                context.run.owner,
                context.run.run,
                &change.path,
            );
        }
        let context = context.clone();
        let result = crate::store_workers::call(&self.inner.store_workers, self.inner.store.clone(), move |store| {
            let _mutation = mutation_lock
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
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
                let installed = atomic_replace_project_file(&change.target, change.before_hash.as_ref(), change.after);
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
                let run = context.run.run;
                let seat = context.run.owner;
                let tool_round = context.tool_round;
                let Some(capture) = captures.get(index).map(|entry| &entry.capture) else {
                    return Ok(patch_error("outcome_unknown", "patch capture disappeared; inspect the files before retrying"));
                };
                let completion = if capture.snapshot_available && !undo_unavailable {
                    let Some(snapshot_key) = capture.snapshot_key.clone() else {
                        return Ok(patch_error("outcome_unknown", "patch snapshot key disappeared; inspect the files before retrying"));
                    };
                    let completed_image = ProjectMutationAfterImage { snapshot_key, after_hash };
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
        let capture = match store.capture_project_mutation_before_target(
            root,
            project,
            context.run.run,
            context.run.owner,
            context.tool_round,
            &change.target,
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
            captures.push(CapturedSnapshot { capture });
            discard_patch_captures(store, project, context, &captures);
            return Err(format!(
                "{} changed while the patch was being prepared",
                change.path
            ));
        }
        captures.push(CapturedSnapshot { capture });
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
        let Some(snapshot_key) = captured.capture.snapshot_key.as_deref() else {
            tracing::warn!(%project, run = %context.run.run, "new project mutation capture had no snapshot key");
            continue;
        };
        if store
            .discard_project_mutation_capture(
                project,
                context.run.run,
                context.run.owner,
                context.tool_round,
                snapshot_key,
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
    receipts: HashMap<String, crate::project_edit::ReadReceipt>,
) -> Result<Vec<StreamPlannedFileChange>, ToolOutcome> {
    match tokio::task::spawn_blocking(move || {
        hull_store::validate_project_root(&root).map_err(|_| ApplyPatchError::InvalidPath)?;
        let mut seen_targets = BTreeSet::new();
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
                        let target = crate::project_file_write::resolve_project_mutation_target(
                            &root, path, false,
                        )
                        .map_err(|_| ApplyPatchError::InvalidPath)?;
                        if target.identity != receipt.identity {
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
                        let target = crate::project_file_write::resolve_project_mutation_target(
                            &root, path, false,
                        )
                        .map_err(|_| ApplyPatchError::InvalidPath)?;
                        if target.identity != receipt.identity {
                            return Err(ApplyPatchError::StaleRead);
                        }
                    }
                    Operation::Add { .. } => {}
                }
                spool_patch_after(operation, before)
            },
            |path, before, after| {
                let target =
                    crate::project_file_write::resolve_project_mutation_target(&root, &path, false)
                        .map_err(|_| ApplyPatchError::InvalidPath)?;
                let identity = &target.identity;
                let key = format!(
                    "{}:{}:{}",
                    identity.parent_device, identity.parent_inode, identity.leaf_name_hex
                );
                if !seen_targets.insert(key) {
                    return Err(ApplyPatchError::DuplicatePath);
                }
                Ok(StreamPlannedFileChange {
                    path,
                    target,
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

fn confirmed_patch_paths(applied: &[String]) -> String {
    if applied.is_empty() {
        "none".to_owned()
    } else {
        applied.join(", ")
    }
}

fn partial_patch_message(reason: &str, applied: &[String]) -> String {
    if applied.is_empty() {
        format!("{reason}; no files changed")
    } else {
        format!(
            "{reason}; files changed before stopping: {}. Files not listed here were not installed; inspect the changed files before retrying",
            applied.join(", ")
        )
    }
}

/// Parses V4A operations and validates every change against an immutable view of the files.
/// Callers must not write anything until this function returns successfully.
#[cfg(test)]
pub(crate) fn validate_patch(
    patch_text: &str,
    read_file: impl FnMut(&str) -> Result<Option<Vec<u8>>, ApplyPatchError>,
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
    mut read_file: impl FnMut(&str) -> Result<Option<Vec<u8>>, ApplyPatchError>,
    mut build_after: impl FnMut(
        &Operation,
        Option<&[u8]>,
    ) -> Result<Option<PlannedAfter<T>>, ApplyPatchError>,
    mut keep_change: impl FnMut(
        String,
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
        if !seen.insert(path.clone()) {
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

fn read_project_file(root: &Path, path: &str) -> Result<Option<Vec<u8>>, ApplyPatchError> {
    let target = crate::project_file_write::resolve_project_mutation_target(root, path, false)
        .map_err(|_| {
            let requested = Path::new(path);
            let candidate = if requested.is_absolute() {
                requested.to_path_buf()
            } else {
                root.join(requested)
            };
            if candidate.parent().is_some_and(|parent| !parent.exists()) {
                ApplyPatchError::MissingParentDirectory
            } else {
                ApplyPatchError::InvalidPath
            }
        })?;
    read_project_target(&target)
}

fn read_project_target(target: &ProjectMutationTarget) -> Result<Option<Vec<u8>>, ApplyPatchError> {
    crate::project_file_write::verify_target_identity(target)
        .map_err(|_| ApplyPatchError::FilesystemFailure)?;
    let metadata = match fs::metadata(&target.absolute_path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(ApplyPatchError::FilesystemFailure),
    };
    if !metadata.is_file() {
        return Err(ApplyPatchError::InvalidPath);
    }
    let mut file = crate::project_file_read::open_project_path(&target.absolute_path)
        .map_err(|_| ApplyPatchError::FilesystemFailure)?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)
        .map_err(|_| ApplyPatchError::FilesystemFailure)?;
    Ok(Some(bytes))
}

#[cfg(test)]
fn apply_changes(
    root: &Path,
    changes: &[PlannedFileChange],
    cancelled: impl Fn() -> bool,
) -> Result<Vec<String>, ToolOutcome> {
    let mut applied = Vec::with_capacity(changes.len());
    for change in changes {
        if cancelled() {
            return Err(patch_error(
                "cancelled",
                &partial_patch_message("patch was cancelled", &applied),
            ));
        }
        let target =
            crate::project_file_write::resolve_project_mutation_target(root, &change.path, false)
                .map_err(|_| {
                patch_error(
                    "patch_install_failed",
                    &partial_patch_message(&format!("invalid path {}", change.path), &applied),
                )
            })?;
        let expected_hash = change.before.as_deref().map(ContentHash::sha256);
        match atomic_replace_project_file(
            &target,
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
