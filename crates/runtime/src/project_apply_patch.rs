use std::{
    collections::BTreeSet,
    fs::{self, File, OpenOptions, Permissions},
    io::{Read, Write},
    path::{Path, PathBuf},
};

use hull_core::ProjectRelativePath;
use thiserror::Error;

use crate::project_operation::ProjectOperationOwner;
use crate::{Runtime, project_mutation::ProjectMutationContext};
use hull_core::{CommandId, ContentBlock, ContentHash, ProjectId, ToolCall, ToolOutcome};
use hull_store::{
    PatchRecoveryWrite, ProjectMutationAfterImage, ProjectMutationCapture, StoreError,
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

pub(crate) enum PatchWorkerError {
    Operation,
    Completion,
    Join,
}

pub(super) async fn run_patch_worker<T>(
    operation: &ProjectOperationOwner,
    worker: impl FnOnce() -> T + Send + 'static,
) -> Result<T, PatchWorkerError>
where
    T: Send + 'static,
{
    let permit = operation
        .fork_worker()
        .map_err(|_| PatchWorkerError::Operation)?;
    tokio::task::spawn_blocking(move || {
        let result = worker();
        permit
            .complete_after_quiescence()
            .map_err(|_| PatchWorkerError::Completion)?;
        Ok(result)
    })
    .await
    .map_err(|_| PatchWorkerError::Join)?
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

struct StagedChange {
    command_id: CommandId,
    change: PlannedFileChange,
    target: PathBuf,
    stage: Option<PathBuf>,
    permissions: Option<Permissions>,
    journaled: bool,
}

struct InstallFailure {
    failed_path: ProjectRelativePath,
    rollback_failed_paths: Vec<ProjectRelativePath>,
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
    operation: &ProjectOperationOwner,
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
        stage_and_install_patch(&root, planned, CancellationToken::new(), operation)
            .await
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
    // Keep the journal/install/rollback/settlement sequence together so every early return is
    // reviewable against the durable batch state it leaves behind.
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

        let batch_id = CommandId::new();
        let command_ids = planned.iter().map(|_| CommandId::new()).collect::<Vec<_>>();
        let recovery_writes = planned
            .iter()
            .zip(&command_ids)
            .map(|(change, command_id)| PatchRecoveryWrite {
                command_id: *command_id,
                path: change.path.clone(),
                before_hash: change.before.as_deref().map(ContentHash::sha256),
                after_hash: change.after.as_deref().map(ContentHash::sha256),
            })
            .collect::<Vec<_>>();
        let journal_root = root.clone();
        let run = context.run.run;
        let tool_round = context.tool_round;
        let fence = context.fence();
        let operation = context.operation.clone();
        if let Err(error) = self
            .store_call(move |store| {
                store.prepare_project_patch_batch(
                    batch_id,
                    journal_root,
                    project,
                    run,
                    tool_round,
                    &recovery_writes,
                    fence,
                    &operation,
                )
            })
            .await
        {
            return patch_error("patch_failed", &error.to_string());
        }
        let mut staged = match run_patch_worker(&context.operation_owner, {
            let root = root.clone();
            move || stage_patch_with_ids(&root, planned, command_ids)
        })
        .await
        {
            Ok(Ok(staged)) => staged,
            Ok(Err(error)) => {
                let _ = self
                    .retire_patch_batch(batch_id, project, &root, context)
                    .await;
                return patch_error("patch_failed", &error.to_string());
            }
            Err(_) => {
                return patch_error(
                    "patch_rollback",
                    "patch staging outcome could not be verified; recovery journal retained",
                );
            }
        };
        let captures = match self
            .capture_patch_snapshots(
                project,
                &root,
                context,
                &staged
                    .iter()
                    .map(|item| item.change.clone())
                    .collect::<Vec<_>>(),
            )
            .await
        {
            Ok(captures) => captures,
            Err(error) => {
                let _ = self
                    .retire_patch_batch(batch_id, project, &root, context)
                    .await;
                cleanup_stages(&staged);
                return patch_error("snapshot_failed", &error);
            }
        };
        if cancellation.is_cancelled() {
            let _ = self
                .retire_patch_batch(batch_id, project, &root, context)
                .await;
            cleanup_stages(&staged);
            return patch_error("cancelled", "patch was cancelled before any files changed");
        }
        let Ok((installed, result)) = run_patch_worker(&context.operation_owner, {
            let cancellation = cancellation.clone();
            move || {
                let result = install_staged_patch(&mut staged, |_, _| {
                    if cancellation.is_cancelled() {
                        Err(())
                    } else {
                        Ok(())
                    }
                });
                (staged, result)
            }
        })
        .await
        else {
            return patch_error(
                "patch_rollback",
                "patch installation outcome could not be verified; recovery journal retained",
            );
        };
        staged = installed;
        if let Err(failure) = result {
            if failure.rollback_failed_paths.is_empty() {
                if let Err(error) = self
                    .retire_patch_batch(batch_id, project, &root, context)
                    .await
                {
                    return patch_error(
                        "patch_rollback",
                        &format!(
                            "files were restored but the recovery journal could not be retired: {error}"
                        ),
                    );
                }
                self.discard_patch_captures(project, context, &captures)
                    .await;
            }
            return install_failure_outcome(&failure);
        }
        if cancellation.is_cancelled() {
            let rollback = rollback_staged_patch_async(staged, &context.operation_owner).await;
            if matches!(&rollback, Ok(paths) if paths.is_empty()) {
                let _ = self
                    .retire_patch_batch(batch_id, project, &root, context)
                    .await;
                self.discard_patch_captures(project, context, &captures)
                    .await;
            }
            return match rollback {
                Ok(paths) if paths.is_empty() => patch_error(
                    "cancelled",
                    "patch was cancelled and all changed files were restored",
                ),
                Ok(paths) => patch_error(
                    "patch_rollback",
                    &format!(
                        "patch was cancelled; rollback could not restore: {}",
                        display_paths(&paths)
                    ),
                ),
                Err(()) => patch_error(
                    "patch_rollback",
                    "patch was cancelled; rollback could not be verified",
                ),
            };
        }
        if let Err(error) = self
            .complete_patch_snapshots(batch_id, project, &root, context, &staged)
            .await
        {
            let rollback_failed_paths =
                rollback_staged_patch_async(staged, &context.operation_owner).await;
            if matches!(&rollback_failed_paths, Ok(paths) if paths.is_empty()) {
                let _ = self
                    .retire_patch_batch(batch_id, project, &root, context)
                    .await;
                self.discard_patch_captures(project, context, &captures)
                    .await;
            }
            return match rollback_failed_paths {
                Ok(paths) if paths.is_empty() => patch_error("snapshot_failed", &error),
                Ok(paths) => patch_error(
                    "patch_rollback",
                    &format!(
                        "snapshot completion failed: {error}; rollback could not restore: {}",
                        display_paths(&paths)
                    ),
                ),
                Err(()) => patch_error(
                    "patch_rollback",
                    &format!("snapshot completion failed: {error}; rollback could not be verified"),
                ),
            };
        }

        ToolOutcome::Success {
            content: vec![ContentBlock::Text {
                text: format!("Applied patch to {} project files.", staged.len()),
            }],
        }
    }

    async fn complete_patch_snapshots(
        &self,
        batch_id: CommandId,
        project: ProjectId,
        root: &Path,
        context: &ProjectMutationContext,
        staged: &[StagedChange],
    ) -> Result<(), String> {
        let after_images = staged
            .iter()
            .map(|item| ProjectMutationAfterImage {
                path: item.change.path.clone(),
                after_hash: item.change.after.as_deref().map(ContentHash::sha256),
            })
            .collect::<Vec<_>>();
        let run = context.run.run;
        let seat = context.fence().seat;
        let tool_round = context.tool_round;
        let fence = context.fence();
        let operation = context.operation.clone();
        let root = root.to_path_buf();
        self.store_call(move |store| {
            store.complete_project_patch_batch(
                batch_id,
                root,
                project,
                run,
                seat,
                tool_round,
                &after_images,
                fence,
                &operation,
            )
        })
        .await
        .map_err(|error| error.to_string())
    }

    async fn retire_patch_batch(
        &self,
        batch_id: CommandId,
        project: ProjectId,
        root: &Path,
        context: &ProjectMutationContext,
    ) -> Result<(), String> {
        let root = root.to_path_buf();
        let run = context.run.run;
        let fence = context.fence();
        let operation = context.operation.clone();
        self.store_call(move |store| {
            store.retire_project_patch_batch(batch_id, root, project, run, fence, &operation)
        })
        .await
        .map_err(|error| error.to_string())
    }

    async fn capture_patch_snapshots(
        &self,
        project: ProjectId,
        root: &Path,
        context: &ProjectMutationContext,
        changes: &[PlannedFileChange],
    ) -> Result<Vec<CapturedSnapshot>, String> {
        let mut captures = Vec::with_capacity(changes.len());
        for change in changes {
            let expected_hash = change.before.as_deref().map(ContentHash::sha256);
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
) -> Result<Vec<PlannedFileChange>, ToolOutcome> {
    match tokio::task::spawn_blocking(move || {
        let root = fs::canonicalize(root).map_err(|_| ApplyPatchError::InvalidPath)?;
        validate_patch(&patch, |path| read_project_file(&root, path))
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

async fn stage_and_install_patch(
    root: &Path,
    planned: Vec<PlannedFileChange>,
    cancellation: CancellationToken,
    operation: &ProjectOperationOwner,
) -> Result<Vec<StagedChange>, ToolOutcome> {
    let root = root.to_path_buf();
    let mut staged = run_patch_worker(operation, move || stage_patch(&root, planned))
        .await
        .map_err(|_| patch_error("patch_failed", "patch staging could not complete"))?
        .map_err(|error| patch_error("patch_failed", &error.to_string()))?;
    let (staged, result) = run_patch_worker(operation, move || {
        let result = install_staged_patch(&mut staged, |_, _| {
            if cancellation.is_cancelled() {
                Err(())
            } else {
                Ok(())
            }
        });
        (staged, result)
    })
    .await
    .map_err(|_| {
        patch_error(
            "patch_rollback",
            "undo install outcome could not be verified",
        )
    })?;
    result.map_err(|failure| install_failure_outcome(&failure))?;
    Ok(staged)
}

async fn rollback_staged_patch_async(
    staged: Vec<StagedChange>,
    operation: &ProjectOperationOwner,
) -> Result<Vec<ProjectRelativePath>, ()> {
    run_patch_worker(operation, move || rollback_staged_patch(&staged))
        .await
        .map_err(|_| ())
}

fn patch_error(code: &str, message: &str) -> ToolOutcome {
    ToolOutcome::Error {
        code: code.to_owned(),
        message: message.to_owned(),
    }
}

/// Unresolved rollback leaves pending snapshots as the only fail-closed startup marker.
#[cfg(test)]
fn patch_outcome_requires_recovery_marker(outcome: &ToolOutcome) -> bool {
    matches!(outcome, ToolOutcome::Error { code, .. } if code == "patch_rollback")
}

fn install_failure_outcome(failure: &InstallFailure) -> ToolOutcome {
    let message = if failure.rollback_failed_paths.is_empty() {
        format!(
            "install failed at {}; earlier files were restored",
            failure.failed_path
        )
    } else {
        format!(
            "install failed at {}; rollback could not restore: {}",
            failure.failed_path,
            display_paths(&failure.rollback_failed_paths)
        )
    };
    let code = if failure.rollback_failed_paths.is_empty() {
        "patch_install_failed"
    } else {
        "patch_rollback"
    };
    patch_error(code, &message)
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
pub(crate) fn validate_patch(
    patch_text: &str,
    mut read_file: impl FnMut(&ProjectRelativePath) -> Result<Option<Vec<u8>>, ApplyPatchError>,
) -> Result<Vec<PlannedFileChange>, ApplyPatchError> {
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
        let after = match operation {
            Operation::Add { lines, .. } => {
                if before.is_some() {
                    return Err(ApplyPatchError::InvalidFileState);
                }
                Some(join_added_lines(&lines).into_bytes())
            }
            Operation::Update { hunks, .. } => {
                let current = before.as_deref().ok_or(ApplyPatchError::InvalidFileState)?;
                Some(apply_hunks(current, &hunks)?.into_bytes())
            }
            Operation::Delete { .. } => {
                if before.is_none() {
                    return Err(ApplyPatchError::InvalidFileState);
                }
                None
            }
        };
        if after
            .as_ref()
            .is_some_and(|bytes| bytes.len() as u64 > MAX_BEFORE_IMAGE_BYTES)
        {
            return Err(ApplyPatchError::PatchTooLarge);
        }
        changes.push(PlannedFileChange {
            path,
            before,
            after,
        });
    }
    Ok(changes)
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

fn apply_hunks(source: &[u8], hunks: &[Hunk]) -> Result<String, ApplyPatchError> {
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

    let result = lines.into_iter().fold(String::new(), |mut output, line| {
        output.push_str(&line.text);
        output.push_str(&line.ending);
        output
    });
    Ok(result)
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

fn stage_patch(
    root: &Path,
    changes: Vec<PlannedFileChange>,
) -> Result<Vec<StagedChange>, ApplyPatchError> {
    stage_patch_inner(root, changes, None)
}

fn stage_patch_with_ids(
    root: &Path,
    changes: Vec<PlannedFileChange>,
    command_ids: Vec<CommandId>,
) -> Result<Vec<StagedChange>, ApplyPatchError> {
    if changes.len() != command_ids.len() {
        return Err(ApplyPatchError::FilesystemFailure);
    }
    stage_patch_inner(root, changes, Some(command_ids))
}

fn stage_patch_inner(
    root: &Path,
    changes: Vec<PlannedFileChange>,
    command_ids: Option<Vec<CommandId>>,
) -> Result<Vec<StagedChange>, ApplyPatchError> {
    let journaled = command_ids.is_some();
    let mut command_ids = command_ids.map(Vec::into_iter);
    let mut staged = Vec::with_capacity(changes.len());
    for change in changes {
        let command_id = match command_ids.as_mut() {
            Some(ids) => {
                if let Some(command_id) = ids.next() {
                    command_id
                } else {
                    cleanup_stages(&staged);
                    return Err(ApplyPatchError::FilesystemFailure);
                }
            }
            None => CommandId::new(),
        };
        let result = (|| {
            let target = checked_target(root, &change.path)?;
            if read_project_file(root, &change.path)? != change.before {
                return Err(ApplyPatchError::InvalidContext);
            }
            let permissions = change
                .before
                .as_ref()
                .map(|_| fs::metadata(&target).map(|metadata| metadata.permissions()))
                .transpose()
                .map_err(|_| ApplyPatchError::FilesystemFailure)?;
            let stage = change
                .after
                .as_ref()
                .map(|bytes| {
                    if journaled {
                        write_temporary_at(
                            &patch_stage_path(&target, command_id),
                            bytes,
                            permissions.as_ref(),
                        )
                    } else {
                        write_temporary(
                            target.parent().unwrap_or(root),
                            bytes,
                            permissions.as_ref(),
                        )
                    }
                })
                .transpose()?;
            Ok(StagedChange {
                command_id,
                change,
                target,
                stage,
                permissions,
                journaled,
            })
        })();
        match result {
            Ok(change) => staged.push(change),
            Err(error) => {
                cleanup_stages(&staged);
                return Err(error);
            }
        }
    }
    Ok(staged)
}

fn patch_stage_path(target: &Path, command_id: CommandId) -> PathBuf {
    target
        .parent()
        .unwrap_or(Path::new("."))
        .join(format!(".hull-apply-{command_id}.tmp"))
}

fn write_temporary_at(
    path: &Path,
    bytes: &[u8],
    permissions: Option<&Permissions>,
) -> Result<PathBuf, ApplyPatchError> {
    let (mut file, default_permissions) =
        create_private_temp_file(path).map_err(|_| ApplyPatchError::FilesystemFailure)?;
    let result = (|| {
        file.write_all(bytes)?;
        file.set_permissions(permissions.cloned().unwrap_or(default_permissions))?;
        file.sync_all()?;
        sync_parent(path)?;
        Ok::<_, std::io::Error>(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(path);
        return Err(ApplyPatchError::FilesystemFailure);
    }
    Ok(path.to_path_buf())
}

fn write_temporary(
    parent: &Path,
    bytes: &[u8],
    permissions: Option<&Permissions>,
) -> Result<PathBuf, ApplyPatchError> {
    for _ in 0..3 {
        let path = parent.join(format!(".hull-apply-{}.tmp", hull_core::CommandId::new()));
        let (mut file, default_permissions) = match create_private_temp_file(&path) {
            Ok(created) => created,
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(_) => return Err(ApplyPatchError::FilesystemFailure),
        };
        let result = (|| {
            file.write_all(bytes)?;
            file.set_permissions(permissions.cloned().unwrap_or(default_permissions))?;
            file.sync_all()?;
            Ok::<_, std::io::Error>(())
        })();
        if result.is_err() {
            let _ = fs::remove_file(&path);
            return Err(ApplyPatchError::FilesystemFailure);
        }
        return Ok(path);
    }
    Err(ApplyPatchError::FilesystemFailure)
}

fn create_private_temp_file(path: &Path) -> Result<(File, Permissions), std::io::Error> {
    let default_permissions = default_file_permissions(path.parent().unwrap_or(Path::new(".")))?;
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let file = options.open(path)?;
    Ok((file, default_permissions))
}

#[cfg(unix)]
fn default_file_permissions(parent: &Path) -> Result<Permissions, std::io::Error> {
    use std::os::unix::fs::OpenOptionsExt;

    for _ in 0..3 {
        let path = parent.join(format!(".hull-mode-{}.tmp", hull_core::CommandId::new()));
        let mut options = OpenOptions::new();
        options.write(true).create_new(true).mode(0o666);
        let file = match options.open(&path) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        };
        let permissions = match file.metadata() {
            Ok(metadata) => metadata.permissions(),
            Err(error) => {
                drop(file);
                let _ = fs::remove_file(&path);
                return Err(error);
            }
        };
        drop(file);
        fs::remove_file(&path)?;
        return Ok(permissions);
    }
    Err(std::io::Error::new(
        std::io::ErrorKind::AlreadyExists,
        "could not create permissions probe",
    ))
}

#[cfg(not(unix))]
fn default_file_permissions(parent: &Path) -> Result<Permissions, std::io::Error> {
    let path = parent.join(format!(".hull-mode-{}.tmp", hull_core::CommandId::new()));
    let file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)?;
    let permissions = file.metadata().map(|metadata| metadata.permissions());
    drop(file);
    let permissions = match permissions {
        Ok(permissions) => permissions,
        Err(error) => {
            let _ = fs::remove_file(&path);
            return Err(error);
        }
    };
    fs::remove_file(&path)?;
    Ok(permissions)
}

fn install_staged_patch(
    staged: &mut [StagedChange],
    mut before_install: impl FnMut(usize, &StagedChange) -> Result<(), ()>,
) -> Result<(), InstallFailure> {
    for index in 0..staged.len() {
        let path = staged[index].change.path.clone();
        let result =
            before_install(index, &staged[index]).and_then(|()| install_one(&staged[index]));
        if result.is_ok() {
            continue;
        }

        let mut rollback_failed_paths = Vec::new();
        for item in staged[..=index].iter().rev() {
            if !restore_before_if_needed(item) {
                rollback_failed_paths.push(item.change.path.clone());
            }
        }
        cleanup_stages(staged);
        return Err(InstallFailure {
            failed_path: path,
            rollback_failed_paths,
        });
    }
    Ok(())
}

fn install_one(staged: &StagedChange) -> Result<(), ()> {
    if read_project_file_from_target(&staged.target)? != staged.change.before {
        return Err(());
    }
    match (&staged.change.after, &staged.stage) {
        (Some(_), Some(stage)) => fs::rename(stage, &staged.target).map_err(|_| ())?,
        (None, None) => fs::remove_file(&staged.target).map_err(|_| ())?,
        _ => return Err(()),
    }
    sync_parent(&staged.target).map_err(|_| ())
}

fn restore_before_if_needed(staged: &StagedChange) -> bool {
    let Ok(current) = read_project_file_from_target(&staged.target) else {
        return false;
    };
    if current == staged.change.before {
        return true;
    }
    if current != staged.change.after {
        return false;
    }
    match &staged.change.before {
        Some(bytes) => {
            let parent = staged.target.parent().unwrap_or(Path::new("."));
            let temporary = if staged.journaled {
                write_temporary_at(
                    &patch_stage_path(&staged.target, staged.command_id),
                    bytes,
                    staged.permissions.as_ref(),
                )
            } else {
                write_temporary(parent, bytes, staged.permissions.as_ref())
            };
            let Ok(temporary) = temporary else {
                return false;
            };
            if fs::rename(&temporary, &staged.target).is_err() {
                let _ = fs::remove_file(temporary);
                return false;
            }
            sync_parent(&staged.target).is_ok()
        }
        None => fs::remove_file(&staged.target)
            .and_then(|()| sync_parent(&staged.target))
            .is_ok(),
    }
}

fn read_project_file_from_target(target: &Path) -> Result<Option<Vec<u8>>, ()> {
    let metadata = match fs::symlink_metadata(target) {
        Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_file() => return Err(()),
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(()),
    };
    if metadata.len() > MAX_BEFORE_IMAGE_BYTES {
        return Err(());
    }
    let mut bytes = Vec::new();
    File::open(target)
        .and_then(|file| {
            file.take(MAX_BEFORE_IMAGE_BYTES + 1)
                .read_to_end(&mut bytes)
        })
        .map_err(|_| ())?;
    if bytes.len() as u64 > MAX_BEFORE_IMAGE_BYTES {
        return Err(());
    }
    Ok(Some(bytes))
}

fn rollback_staged_patch(staged: &[StagedChange]) -> Vec<ProjectRelativePath> {
    staged
        .iter()
        .rev()
        .filter(|item| !restore_before_if_needed(item))
        .map(|item| item.change.path.clone())
        .collect()
}

fn sync_parent(target: &Path) -> Result<(), std::io::Error> {
    if let Some(parent) = target.parent() {
        File::open(parent)?.sync_all()?;
    }
    Ok(())
}

fn cleanup_stages(staged: &[StagedChange]) {
    for change in staged {
        if let Some(stage) = &change.stage {
            let _ = fs::remove_file(stage);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        ApplyPatchError, MAX_BEFORE_IMAGE_BYTES, PlannedFileChange, create_private_temp_file,
        install_one, install_staged_patch, read_project_file, restore_project_mutation_snapshots,
        stage_patch, validate_patch, write_temporary, write_temporary_at,
    };
    use crate::project_operation::ProjectOperationOwner;
    use hull_core::{CommandId, ContentHash, ProjectId, ProjectRelativePath, RunId, SeatId};
    use hull_store::{ProjectMutationSnapshot, ProjectMutationSnapshotState, Store};
    use std::collections::BTreeMap;
    use tempfile::TempDir;

    fn path(value: &str) -> ProjectRelativePath {
        ProjectRelativePath::new(value.to_owned()).unwrap()
    }

    #[cfg(unix)]
    #[test]
    fn write_temporary_uses_default_mode_for_new_targets() {
        use std::os::unix::fs::{PermissionsExt, symlink};

        let temporary = TempDir::new().unwrap();
        let private_path = temporary.path().join("private.tmp");
        let (file, default_permissions) = create_private_temp_file(&private_path).unwrap();
        let default_mode = default_permissions.mode() & 0o777;
        assert_eq!(file.metadata().unwrap().permissions().mode() & 0o777, 0o600);
        assert!(std::fs::read_dir(temporary.path()).unwrap().all(|entry| {
            !entry
                .unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with(".hull-mode-")
        }));
        drop(file);
        std::fs::remove_file(private_path).unwrap();

        let ordinary_path = temporary.path().join("ordinary.tmp");
        let ordinary_file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&ordinary_path)
            .unwrap();
        assert_eq!(
            ordinary_file.metadata().unwrap().permissions().mode() & 0o777,
            default_mode
        );
        drop(ordinary_file);

        let new_target = write_temporary(temporary.path(), b"new file", None).unwrap();
        assert_eq!(
            std::fs::metadata(new_target).unwrap().permissions().mode() & 0o777,
            default_mode
        );

        let journaled_new = write_temporary_at(
            &temporary.path().join("journaled-new.tmp"),
            b"journaled new file",
            None,
        )
        .unwrap();
        assert_eq!(
            std::fs::metadata(journaled_new)
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            default_mode
        );

        let existing_mode = std::fs::Permissions::from_mode(0o640);
        let restored =
            write_temporary(temporary.path(), b"restored content", Some(&existing_mode)).unwrap();
        assert_eq!(
            std::fs::metadata(restored).unwrap().permissions().mode() & 0o777,
            0o640
        );

        let journaled_existing = write_temporary_at(
            &temporary.path().join("journaled-existing.tmp"),
            b"journaled restored content",
            Some(&existing_mode),
        )
        .unwrap();
        assert_eq!(
            std::fs::metadata(journaled_existing)
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o640
        );

        let unrelated = temporary.path().join("unrelated.txt");
        let collision = temporary.path().join("collision.tmp");
        std::fs::write(&unrelated, b"keep").unwrap();
        symlink(&unrelated, &collision).unwrap();
        assert!(create_private_temp_file(&collision).is_err());
        assert!(
            std::fs::symlink_metadata(&collision)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert_eq!(std::fs::read(unrelated).unwrap(), b"keep");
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
        let store = Store::open(temporary.path().join("hull.sqlite3")).unwrap();
        store
            .create_project(CommandId::new(), project, "Undo snapshot test")
            .unwrap();
        let operation =
            ProjectOperationOwner::new(store.begin_project_operation(project).unwrap(), project);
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

        let report = restore_project_mutation_snapshots(root.clone(), snapshots, &operation)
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
    fn install_failure_restores_changes_at_every_file_boundary() {
        for failed_index in 0..3 {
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
            let changes =
                validate_patch(patch, |path| Ok(files.get(path.as_str()).cloned())).unwrap();
            let mut staged = stage_patch(root, changes).unwrap();

            let failure = install_staged_patch(&mut staged, |index, change| {
                if index == failed_index {
                    // Model an install that changed the target but failed before reporting success,
                    // such as a parent-directory sync error after the rename.
                    install_one(change)?;
                    Err(())
                } else {
                    install_one(change)
                }
            })
            .unwrap_err();

            assert_eq!(failure.rollback_failed_paths, Vec::new());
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
                b"before three\n"
            );
        }
    }

    #[test]
    fn unverified_patch_rollback_keeps_recovery_marker() {
        use super::{
            InstallFailure, ToolOutcome, install_failure_outcome,
            patch_outcome_requires_recovery_marker,
        };

        let uncertain = install_failure_outcome(&InstallFailure {
            failed_path: path("one.txt"),
            rollback_failed_paths: vec![path("one.txt")],
        });
        assert!(patch_outcome_requires_recovery_marker(&uncertain));
        assert!(matches!(uncertain, ToolOutcome::Error { code, .. } if code == "patch_rollback"));

        let restored = install_failure_outcome(&InstallFailure {
            failed_path: path("one.txt"),
            rollback_failed_paths: Vec::new(),
        });
        assert!(!patch_outcome_requires_recovery_marker(&restored));
    }
}
