use std::{
    collections::BTreeSet,
    fs::{self, File},
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
};

use hull_core::ProjectRelativePath;
use thiserror::Error;

use crate::{Runtime, project_mutation::ProjectMutationContext};
use hull_core::{ContentBlock, ContentHash, ProjectId, ToolCall, ToolOutcome};
use hull_store::{
    ProjectFileWriteError, ProjectMutationAfterImage, ProjectMutationCapture, StoreError,
    atomic_replace_project_file,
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
    #[allow(clippy::too_many_lines)]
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
        let planned = match validate_project_patch(root.clone(), patch.to_owned()).await {
            Ok(planned) => planned,
            Err(error) => return error,
        };
        if cancellation.is_cancelled() {
            return patch_error("cancelled", "patch was cancelled before any files changed");
        }

        let _admission = self.project_write_lock(project).await;
        for change in &planned {
            let Some(before_hash) = &change.before_hash else {
                continue;
            };
            match crate::project_edit::read_hash(
                self,
                context.run.owner,
                &root,
                change.path.as_str(),
            ) {
                None => {
                    return patch_error(
                        "read_required",
                        &format!("read {} before patching it", change.path),
                    );
                }
                Some(hash) if &hash != before_hash => {
                    return patch_error(
                        "file_changed",
                        &format!("{} changed since you read it; read it again", change.path),
                    );
                }
                Some(_) => {}
            }
        }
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

        let planned_count = planned.len();
        let mut applied = Vec::with_capacity(planned_count);
        let mut undo_unavailable = false;
        for (index, change) in planned.into_iter().enumerate() {
            if cancellation.is_cancelled() {
                self.discard_patch_captures(project, context, &captures[index..])
                    .await;
                return patch_error(
                    "cancelled",
                    &partial_patch_message("patch was cancelled", &applied),
                );
            }

            let write_root = root.clone();
            let write_path = change.path.clone();
            let write_hash = change.before_hash.clone();
            let after = change.after;
            let write_path_for_error = write_path.clone();
            let installed = tokio::task::spawn_blocking(move || {
                atomic_replace_project_file(&write_root, &write_path, write_hash.as_ref(), after)
            })
            .await;
            let installed = match installed {
                Ok(installed) => installed,
                Err(_) => {
                    crate::project_edit::invalidate_read(
                        self,
                        context.run.owner,
                        &root,
                        change.path.as_str(),
                    );
                    self.discard_patch_captures(
                        project,
                        context,
                        captures.get(index + 1..).unwrap_or_default(),
                    )
                    .await;
                    return patch_error(
                        "outcome_unknown",
                        &partial_patch_message(
                            &format!(
                                "installation outcome for {} is unknown; read it before retrying",
                                change.path
                            ),
                            &applied,
                        ),
                    );
                }
            };
            let after_hash = match installed {
                Ok(hash) => hash,
                Err(ProjectFileWriteError::Conflict) => {
                    self.discard_patch_captures(project, context, &captures[index..])
                        .await;
                    return patch_error(
                        "patch_conflict",
                        &partial_patch_message(
                            &format!(
                                "project file changed before {write_path_for_error} could be installed"
                            ),
                            &applied,
                        ),
                    );
                }
                Err(ProjectFileWriteError::InvalidPath | ProjectFileWriteError::Io) => {
                    self.discard_patch_captures(project, context, &captures[index..])
                        .await;
                    return patch_error(
                        "patch_install_failed",
                        &partial_patch_message(
                            &format!("installation stopped at {write_path_for_error}"),
                            &applied,
                        ),
                    );
                }
            };

            applied.push(change.path.clone());
            let completed_image = ProjectMutationAfterImage {
                path: change.path.clone(),
                after_hash: after_hash.clone(),
            };
            let run = context.run.run;
            let seat = context.run.owner;
            let tool_round = context.tool_round;
            let capture = &captures[index].capture;
            let completion = if capture.snapshot_available && !undo_unavailable {
                self.store_call(move |store| {
                    store.complete_project_mutation_snapshots(
                        project,
                        run,
                        seat,
                        tool_round,
                        std::slice::from_ref(&completed_image),
                    )
                })
                .await
            } else if capture.undo_unavailable_on_install && !undo_unavailable {
                self.store_call(move |store| {
                    store.mark_project_mutation_undo_unavailable(project, run, seat, tool_round)
                })
                .await
            } else {
                Ok(())
            };
            if completion.is_err() {
                crate::project_edit::invalidate_read(
                    self,
                    context.run.owner,
                    &root,
                    change.path.as_str(),
                );
                self.discard_patch_captures(
                    project,
                    context,
                    captures.get(index + 1..).unwrap_or_default(),
                )
                .await;
                return ToolOutcome::Error {
                    code: "outcome_unknown".into(),
                    message: partial_patch_message(
                        &format!(
                            "{} changed, but its undo snapshot could not be completed",
                            change.path
                        ),
                        &applied,
                    ),
                };
            }
            match after_hash {
                Some(hash) => crate::project_edit::record_read(
                    self,
                    context.run.owner,
                    &root,
                    &change.path,
                    hash,
                ),
                None => crate::project_edit::invalidate_read(
                    self,
                    context.run.owner,
                    &root,
                    change.path.as_str(),
                ),
            }
            undo_unavailable |= capture.undo_unavailable_on_install || !capture.snapshot_available;
        }

        ToolOutcome::Success {
            content: vec![ContentBlock::Text {
                text: if undo_unavailable {
                    format!(
                        "Applied patch to {planned_count} project files. Undo is unavailable for this tool round because a complete before-image was not retained."
                    )
                } else {
                    format!("Applied patch to {planned_count} project files.")
                },
            }],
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
            let seat = context.run.owner;
            let tool_round = context.tool_round;
            let capture = self
                .store_call(move |store| {
                    store.capture_project_mutation_before(
                        capture_root,
                        project,
                        run,
                        seat,
                        tool_round,
                        &path,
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
                            "undo snapshot could not be captured for an existing file".into()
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
            let seat = context.run.owner;
            let tool_round = context.tool_round;
            let path = captured.path.clone();
            let _ = self
                .store_call(move |store| {
                    store.discard_project_mutation_capture(project, run, seat, tool_round, &path)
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
        let result = apply_changes(&root, &planned, || cancellation.is_cancelled()).map(|_| ());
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
