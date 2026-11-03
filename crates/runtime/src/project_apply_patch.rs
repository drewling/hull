use std::{
    collections::BTreeSet,
    fs::{self, File, OpenOptions, Permissions},
    io::{Read, Write},
    path::{Path, PathBuf},
};

use hull_core::ProjectRelativePath;
use thiserror::Error;

use crate::{Runtime, project_mutation::ProjectMutationContext};
use hull_core::{ContentBlock, ContentHash, ProjectId, ToolCall, ToolOutcome};
use hull_store::{
    PatchRecoveryBatch, PatchRecoveryChange, ProjectMutationCapture, ProjectWorkerPermit,
    ProjectWorkerRef, RecoveryUse, StoreError,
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
    pub(crate) after_mode: Option<u32>,
    pub(crate) expected_before_mode: Option<u32>,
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
    change: PlannedFileChange,
    target: PathBuf,
    stage: Option<PathBuf>,
    permissions: Option<Permissions>,
}

struct InstallFailure {
    failed_path: ProjectRelativePath,
    rollback_failed_paths: Vec<ProjectRelativePath>,
}

struct CapturedSnapshot {
    path: ProjectRelativePath,
    capture: ProjectMutationCapture,
}

struct PreparedPatchWork {
    worker: ProjectWorkerPermit,
    install_worker: ProjectWorkerPermit,
    install_changes: Vec<PlannedFileChange>,
    journal_changes: Vec<PatchRecoveryChange>,
}

pub(crate) enum PatchWorkGuard {
    ProjectWorker { permit: ProjectWorkerPermit },
    Recovery { permit: RecoveryUse },
}

impl PatchWorkGuard {
    fn complete_after_quiescence(self) -> Result<(), String> {
        match self {
            Self::ProjectWorker { permit } => permit
                .complete_after_quiescence()
                .map_err(|error| error.to_string()),
            Self::Recovery { permit } => {
                drop(permit);
                Ok(())
            }
        }
    }
}

pub(crate) struct SnapshotRestoreReport {
    pub(crate) restored_paths: Vec<ProjectRelativePath>,
    pub(crate) already_restored_paths: Vec<ProjectRelativePath>,
    pub(crate) conflicts: Vec<super::project_undo::ProjectUndoConflict>,
}

/// Returns `true` when every member is at its complete after-image and should become Undo history.
/// Returns `false` after restoring a partial or not-yet-started install to all before-images.
pub(crate) async fn reconcile_prepared_patch_batch(
    project_root: PathBuf,
    batch: PatchRecoveryBatch,
    recovery_use: Option<RecoveryUse>,
) -> Result<bool, String> {
    let mut work_guard = recovery_use.map(|permit| PatchWorkGuard::Recovery { permit });
    let root = fs::canonicalize(project_root)
        .map_err(|_| "project root is unavailable for patch recovery".to_owned())?;
    if !root.is_dir() || root.to_string_lossy() != batch.root_identity {
        return Err("project folder changed since the patch journal was prepared".to_owned());
    }

    let mut all_after = true;
    let mut rollback = Vec::new();
    for member in &batch.members {
        let current = read_project_file(&root, &member.path).map_err(|_| {
            format!(
                "{} cannot be safely read during patch recovery",
                member.path
            )
        })?;
        let current_hash = current.as_deref().map(ContentHash::sha256);
        let before_matches =
            current.is_some() == member.before.is_some() && current_hash == member.before_hash;
        let after_matches =
            current.is_some() == member.after_exists && current_hash == member.after_hash;
        if after_matches && member.before.is_none() && member.after_exists {
            #[cfg(unix)]
            {
                let expected_mode = member.after_mode.ok_or_else(|| {
                    format!(
                        "{} has no saved installed permission mode; recovery was not applied",
                        member.path
                    )
                })?;
                let current_mode = read_project_file_mode(&root, &member.path)
                    .map_err(|_| format!("{} permissions cannot be safely read", member.path))?;
                if current_mode != Some(expected_mode) {
                    return Err(format!(
                        "{} permissions changed outside the interrupted patch; recovery was not applied",
                        member.path
                    ));
                }
            }
        }
        if !before_matches && !after_matches {
            return Err(format!(
                "{} changed outside the interrupted patch; recovery was not applied",
                member.path
            ));
        }
        all_after &= after_matches;
        if !before_matches {
            let current_mode = if after_matches && current.is_some() {
                read_project_file_mode(&root, &member.path).map_err(|_| {
                    format!(
                        "{} permissions cannot be safely read during patch recovery",
                        member.path
                    )
                })?
            } else {
                None
            };
            rollback.push(PlannedFileChange {
                path: member.path.clone(),
                before: current,
                after: member.before.clone(),
                // Patch installation preserves an existing file's mode. If it changed after
                // installation, keep that newer metadata while restoring the before-image.
                after_mode: current_mode.or(member.before_mode),
                expected_before_mode: current_mode,
            });
        }
    }
    if all_after {
        return Ok(true);
    }
    #[cfg(unix)]
    if rollback.iter().any(|change| {
        change.before.is_none() && change.after.is_some() && change.after_mode.is_none()
    }) {
        return Err(
            "a deleted file has no saved permission mode; recovery was not applied".to_owned(),
        );
    }
    if !rollback.is_empty() {
        stage_and_install_patch(&root, rollback, CancellationToken::new(), work_guard.take())
            .await
            .map_err(|outcome| tool_outcome_message(&outcome))?;
    }

    for member in &batch.members {
        let current = read_project_file(&root, &member.path)
            .map_err(|_| format!("{} cannot be verified after patch recovery", member.path))?;
        if current.is_some() != member.before.is_some()
            || current.as_deref().map(ContentHash::sha256) != member.before_hash
        {
            return Err(format!(
                "{} could not be verified at its before-image after patch recovery",
                member.path
            ));
        }
    }
    Ok(false)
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
        let current_mode = if current.is_some() {
            if let Ok(mode) = read_project_file_mode(&root, &snapshot.path) {
                mode
            } else {
                conflicts.push(super::project_undo::ProjectUndoConflict {
                    path: snapshot.path,
                    reason: "file permissions cannot be safely read".to_owned(),
                });
                continue;
            }
        } else {
            None
        };
        planned.push(PlannedFileChange {
            path: snapshot.path,
            before: current,
            after: snapshot.before_bytes,
            after_mode: current_mode.or(snapshot.before_mode),
            expected_before_mode: current_mode,
        });
    }

    let restored_paths = if planned.is_empty() {
        Vec::new()
    } else {
        let paths = planned.iter().map(|change| change.path.clone()).collect();
        stage_and_install_patch(&root, planned, CancellationToken::new(), None)
            .await
            .map_err(|outcome| tool_outcome_message(&outcome))?;
        paths
    };
    Ok(SnapshotRestoreReport {
        restored_paths,
        already_restored_paths,
        conflicts,
    })
}

fn tool_outcome_message(outcome: &ToolOutcome) -> String {
    match outcome {
        ToolOutcome::Error { message, .. } => message.clone(),
        ToolOutcome::Denied { reason } | ToolOutcome::Unknown { reason } => reason.clone(),
        ToolOutcome::Cancelled => "undo was cancelled".to_owned(),
        ToolOutcome::Success { .. } => "undo did not complete".to_owned(),
    }
}

impl Runtime {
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
        let mut planned = match validate_project_patch(root.clone(), patch.to_owned()).await {
            Ok(planned) => planned,
            Err(error) => return error,
        };
        if cancellation.is_cancelled() {
            return patch_error("cancelled", "patch was cancelled before any files changed");
        }
        if let Err(error) = set_expected_after_modes(&root, &mut planned) {
            return patch_error("patch_failed", &error.to_string());
        }

        let PreparedPatchWork {
            worker,
            install_worker,
            install_changes,
            journal_changes,
        } = match self
            .prepare_patch_work(project, &root, context, &planned)
            .await
        {
            Ok(prepared) => prepared,
            Err(outcome) => return outcome,
        };
        let worker_ref = worker.as_ref();
        let staged = match stage_and_install_patch(
            &root,
            install_changes,
            cancellation.clone(),
            Some(PatchWorkGuard::ProjectWorker {
                permit: install_worker,
            }),
        )
        .await
        {
            Ok(staged) => staged,
            Err(error) => {
                return self
                    .finish_rolled_back_patch(project, context, worker, error)
                    .await;
            }
        };
        if cancellation.is_cancelled() {
            return self
                .rollback_cancelled_patch(project, context, worker, staged)
                .await;
        }
        if let Err(error) = self
            .commit_patch_recovery(project, context, &worker_ref, journal_changes)
            .await
        {
            let cutoff = worker_ref.require_recovery();
            let detail = match cutoff {
                Ok(()) => format!("{error}; project admission is closed until recovery"),
                Err(cutoff_error) => format!(
                    "{error}; project admission could not be closed for recovery: {cutoff_error}"
                ),
            };
            return patch_error(
                "patch_rollback",
                &format!(
                    "patch files were installed, but Undo history could not be confirmed; the recovery journal was retained: {detail}"
                ),
            );
        }
        if let Err(error) = worker.complete_after_quiescence() {
            return patch_error(
                "patch_rollback",
                &format!(
                    "patch was committed, but worker admission could not be completed: {error}"
                ),
            );
        }

        ToolOutcome::Success {
            content: vec![ContentBlock::Text {
                text: format!("Applied patch to {} project files.", staged.len()),
            }],
        }
    }

    async fn rollback_cancelled_patch(
        &self,
        project: ProjectId,
        context: &ProjectMutationContext,
        worker: ProjectWorkerPermit,
        staged: Vec<StagedChange>,
    ) -> ToolOutcome {
        let rollback_worker = match context.operation.fork_worker() {
            Ok(worker) => worker,
            Err(error) => {
                let cutoff = worker.as_ref().require_recovery();
                let detail = match cutoff {
                    Ok(()) => format!("{error}; project admission is closed until recovery"),
                    Err(cutoff_error) => format!(
                        "{error}; project admission could not be closed for recovery: {cutoff_error}"
                    ),
                };
                return patch_error(
                    "patch_rollback",
                    &format!(
                        "patch was installed, but rollback could not be scheduled safely: {detail}"
                    ),
                );
            }
        };
        let outcome = rollback_cancelled_patch(
            staged,
            PatchWorkGuard::ProjectWorker {
                permit: rollback_worker,
            },
        )
        .await;
        self.finish_rolled_back_patch(project, context, worker, outcome)
            .await
    }

    async fn finish_rolled_back_patch(
        &self,
        project: ProjectId,
        context: &ProjectMutationContext,
        worker: ProjectWorkerPermit,
        outcome: ToolOutcome,
    ) -> ToolOutcome {
        if is_unverified_patch_rollback(&outcome) {
            return close_patch_admission_for_recovery(worker, outcome);
        }
        let message = tool_outcome_message(&outcome);
        let worker_ref = worker.as_ref();
        if let Err(error) = self
            .settle_rolled_back_patch(project, context, &worker_ref)
            .await
        {
            let detail = match worker_ref.require_recovery() {
                Ok(()) => format!("{error}; project admission is closed until recovery"),
                Err(cutoff_error) => format!(
                    "{error}; project admission could not be closed for recovery: {cutoff_error}"
                ),
            };
            return patch_error(
                "patch_rollback",
                &format!("patch failed: {message}; journal settlement failed: {detail}"),
            );
        }
        if let Err(error) = worker.complete_after_quiescence() {
            return patch_error(
                "patch_rollback",
                &format!("patch failed: {message}; worker completion failed: {error}"),
            );
        }
        outcome
    }

    async fn commit_patch_recovery(
        &self,
        project: ProjectId,
        context: &ProjectMutationContext,
        worker: &ProjectWorkerRef,
        changes: Vec<PatchRecoveryChange>,
    ) -> Result<(), String> {
        let run = context.run.run;
        let seat = context.fence().seat;
        let tool_round = context.tool_round;
        let fence = context.fence();
        let worker = worker.clone();
        self.store_call(move |store| {
            store.commit_patch_recovery_batch(
                project, run, seat, tool_round, fence, &changes, &worker,
            )
        })
        .await
        .map_err(|error| error.to_string())
    }

    async fn settle_rolled_back_patch(
        &self,
        project: ProjectId,
        context: &ProjectMutationContext,
        worker: &ProjectWorkerRef,
    ) -> Result<(), String> {
        let run = context.run.run;
        let seat = context.fence().seat;
        let tool_round = context.tool_round;
        let fence = context.fence();
        let worker = worker.clone();
        self.store_call(move |store| {
            store.settle_rolled_back_patch_batch(project, run, seat, tool_round, fence, &worker)
        })
        .await
        .map_err(|error| error.to_string())
    }

    async fn prepare_patch_work(
        &self,
        project: ProjectId,
        root: &Path,
        context: &ProjectMutationContext,
        planned: &[PlannedFileChange],
    ) -> Result<PreparedPatchWork, ToolOutcome> {
        let captures = self
            .capture_patch_snapshots(project, root, context, planned)
            .await
            .map_err(|error| patch_error("snapshot_failed", &error))?;
        let worker = match context.operation.fork_worker() {
            Ok(worker) => worker,
            Err(error) => {
                self.discard_patch_captures(project, context, &captures)
                    .await;
                return Err(patch_error("snapshot_failed", &error.to_string()));
            }
        };
        let install_worker = match context.operation.fork_worker() {
            Ok(worker) => worker,
            Err(error) => {
                self.discard_patch_captures(project, context, &captures)
                    .await;
                return Err(patch_error("snapshot_failed", &error.to_string()));
            }
        };
        let install_changes = planned
            .iter()
            .zip(&captures)
            .map(|(change, capture)| {
                let observed_mode = capture.capture.observed_mode;
                PlannedFileChange {
                    path: change.path.clone(),
                    before: change.before.clone(),
                    after: change.after.clone(),
                    after_mode: if change.after.is_some() && change.before.is_some() {
                        observed_mode
                    } else {
                        change.after_mode
                    },
                    expected_before_mode: if change.before.is_some() {
                        observed_mode
                    } else {
                        None
                    },
                }
            })
            .collect::<Vec<_>>();
        let journal_changes = planned
            .iter()
            .zip(&captures)
            .zip(&install_changes)
            .map(|((change, capture), install)| PatchRecoveryChange {
                path: change.path.clone(),
                before: change.before.clone(),
                before_mode: capture.capture.observed_mode,
                after: change.after.clone(),
                after_mode: install.after_mode,
                newly_captured_snapshot: capture.capture.newly_captured,
            })
            .collect::<Vec<_>>();
        let journal_root = root.to_path_buf();
        let run = context.run.run;
        let seat = context.fence().seat;
        let tool_round = context.tool_round;
        let fence = context.fence();
        let worker_ref = worker.as_ref();
        let changes_for_prepare = journal_changes.clone();
        if let Err(error) = self
            .store_call(move |store| {
                store.prepare_patch_recovery_batch(
                    &journal_root,
                    project,
                    run,
                    seat,
                    tool_round,
                    fence,
                    &changes_for_prepare,
                    &worker_ref,
                )
            })
            .await
        {
            self.discard_patch_captures(project, context, &captures)
                .await;
            return Err(patch_error("snapshot_failed", &error.to_string()));
        }
        Ok(PreparedPatchWork {
            worker,
            install_worker,
            install_changes,
            journal_changes,
        })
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
    work_guard: Option<PatchWorkGuard>,
) -> Result<Vec<StagedChange>, ToolOutcome> {
    let root_for_stage = root.to_path_buf();
    let (staged, work_guard) = match tokio::task::spawn_blocking(move || {
        let staged = stage_patch(&root_for_stage, planned);
        (staged, work_guard)
    })
    .await
    {
        Ok((Ok(staged), work_guard)) => (staged, work_guard),
        Ok((Err(error), work_guard)) => {
            if let Some(guard) = work_guard
                && let Err(completion_error) = guard.complete_after_quiescence()
            {
                return Err(patch_error(
                    "patch_rollback",
                    &format!(
                        "patch staging failed: {error}; worker admission could not be completed: {completion_error}"
                    ),
                ));
            }
            return Err(patch_error("patch_failed", &error.to_string()));
        }
        Err(_) => {
            return Err(patch_error(
                "patch_failed",
                "patch staging could not complete",
            ));
        }
    };
    if cancellation.is_cancelled() {
        cleanup_stages(&staged);
        if let Some(guard) = work_guard
            && let Err(error) = guard.complete_after_quiescence()
        {
            return Err(patch_error(
                "patch_rollback",
                &format!(
                    "patch was cancelled before installation, but worker admission could not be completed: {error}"
                ),
            ));
        }
        return Err(patch_error(
            "cancelled",
            "patch was cancelled before any files changed",
        ));
    }
    let (staged, result, completion) = tokio::task::spawn_blocking(move || {
        let mut staged = staged;
        let result = install_staged_patch(&mut staged, |_, _| {
            if cancellation.is_cancelled() {
                Err(())
            } else {
                Ok(())
            }
        });
        let quiescent = match &result {
            Ok(()) => true,
            Err(failure) => failure.rollback_failed_paths.is_empty(),
        };
        let completion = if quiescent {
            work_guard.map(PatchWorkGuard::complete_after_quiescence)
        } else {
            drop(work_guard);
            None
        };
        (staged, result, completion)
    })
    .await
    .map_err(|_| {
        patch_error(
            "patch_rollback",
            "patch installation outcome could not be verified",
        )
    })?;
    if let Some(Err(error)) = completion {
        return Err(patch_error(
            "patch_rollback",
            &format!("patch worker quiesced but admission could not be completed: {error}"),
        ));
    }
    result.map_err(|failure| install_failure_outcome(&failure))?;
    Ok(staged)
}

async fn rollback_cancelled_patch(
    staged: Vec<StagedChange>,
    work_guard: PatchWorkGuard,
) -> ToolOutcome {
    match rollback_staged_patch_async(staged, work_guard).await {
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
    }
}

async fn rollback_staged_patch_async(
    staged: Vec<StagedChange>,
    work_guard: PatchWorkGuard,
) -> Result<Vec<ProjectRelativePath>, ()> {
    tokio::task::spawn_blocking(move || {
        let paths = rollback_staged_patch(&staged);
        if paths.is_empty() {
            work_guard.complete_after_quiescence().map_err(|_| ())?;
        } else {
            drop(work_guard);
        }
        Ok(paths)
    })
    .await
    .map_err(|_| ())?
}

fn patch_error(code: &str, message: &str) -> ToolOutcome {
    ToolOutcome::Error {
        code: code.to_owned(),
        message: message.to_owned(),
    }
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
    if failure.rollback_failed_paths.is_empty() {
        patch_error("patch_install_failed", &message)
    } else {
        patch_error("patch_rollback", &message)
    }
}

fn is_unverified_patch_rollback(outcome: &ToolOutcome) -> bool {
    matches!(outcome, ToolOutcome::Error { code, .. } if code == "patch_rollback")
}

fn close_patch_admission_for_recovery(
    worker: ProjectWorkerPermit,
    outcome: ToolOutcome,
) -> ToolOutcome {
    match worker.as_ref().require_recovery() {
        Ok(()) => outcome,
        Err(error) => patch_error(
            "patch_rollback",
            &format!(
                "{}; project admission could not be closed for recovery: {error}",
                tool_outcome_message(&outcome)
            ),
        ),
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
            after_mode: None,
            expected_before_mode: None,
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

#[cfg(unix)]
fn read_project_file_mode(
    root: &Path,
    path: &ProjectRelativePath,
) -> Result<Option<u32>, ApplyPatchError> {
    use std::os::unix::fs::PermissionsExt;

    let target = checked_target(root, path)?;
    let metadata = fs::symlink_metadata(target).map_err(|_| ApplyPatchError::FilesystemFailure)?;
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err(ApplyPatchError::InvalidPath);
    }
    Ok(Some(metadata.permissions().mode() & 0o7777))
}

#[cfg(not(unix))]
fn read_project_file_mode(
    _root: &Path,
    _path: &ProjectRelativePath,
) -> Result<Option<u32>, ApplyPatchError> {
    Ok(None)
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
    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt;

    let mut staged = Vec::with_capacity(changes.len());
    for change in changes {
        let result = (|| {
            let target = checked_target(root, &change.path)?;
            if read_project_file(root, &change.path)? != change.before {
                return Err(ApplyPatchError::InvalidContext);
            }
            #[cfg(unix)]
            if change.after.is_some()
                && change.before.is_some()
                && change.expected_before_mode.is_some_and(|expected| {
                    fs::metadata(&target)
                        .ok()
                        .map(|metadata| metadata.permissions().mode() & 0o7777)
                        != Some(expected)
                })
            {
                return Err(ApplyPatchError::InvalidContext);
            }
            let permissions = change
                .before
                .as_ref()
                .map(|_| fs::metadata(&target).map(|metadata| metadata.permissions()))
                .transpose()
                .map_err(|_| ApplyPatchError::FilesystemFailure)?;
            let target_permissions = change
                .after_mode
                .and_then(permissions_from_mode)
                .or_else(|| permissions.clone());
            let stage = change
                .after
                .as_ref()
                .map(|bytes| {
                    write_temporary(
                        target.parent().unwrap_or(root),
                        bytes,
                        target_permissions.as_ref(),
                    )
                })
                .transpose()?;
            Ok(StagedChange {
                change,
                target,
                stage,
                permissions,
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

#[cfg(unix)]
#[allow(clippy::unnecessary_wraps)] // Non-Unix builds have no permission-mode conversion.
fn permissions_from_mode(mode: u32) -> Option<Permissions> {
    use std::os::unix::fs::PermissionsExt;

    Some(Permissions::from_mode(mode))
}

fn set_expected_after_modes(
    root: &Path,
    changes: &mut [PlannedFileChange],
) -> Result<(), ApplyPatchError> {
    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt;

    for change in changes {
        change.after_mode = if change.after.is_none() || change.before.is_some() {
            None
        } else {
            let target = checked_target(root, &change.path)?;
            match fs::symlink_metadata(&target) {
                Ok(metadata) if metadata.is_file() && !metadata.file_type().is_symlink() => None,
                Ok(_) => return Err(ApplyPatchError::InvalidPath),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    #[cfg(unix)]
                    {
                        Some(
                            default_file_permissions(target.parent().unwrap_or(root))
                                .map_err(|_| ApplyPatchError::FilesystemFailure)?
                                .mode()
                                & 0o7777,
                        )
                    }
                    #[cfg(not(unix))]
                    {
                        None
                    }
                }
                Err(_) => return Err(ApplyPatchError::FilesystemFailure),
            }
        };
    }
    Ok(())
}

#[cfg(not(unix))]
fn permissions_from_mode(_mode: u32) -> Option<Permissions> {
    None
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
    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt;

    if read_project_file_from_target(&staged.target)? != staged.change.before {
        return Err(());
    }
    #[cfg(unix)]
    if let Some(expected_mode) = staged.change.expected_before_mode {
        let current_mode = fs::symlink_metadata(&staged.target)
            .map(|metadata| metadata.permissions().mode() & 0o7777)
            .map_err(|_| ())?;
        if current_mode != expected_mode {
            return Err(());
        }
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
            let Ok(temporary) = write_temporary(parent, bytes, staged.permissions.as_ref()) else {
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
        ApplyPatchError, MAX_BEFORE_IMAGE_BYTES, PlannedFileChange,
        close_patch_admission_for_recovery, create_private_temp_file, install_one,
        install_staged_patch, patch_error, read_project_file, restore_project_mutation_snapshots,
        stage_patch, validate_patch, write_temporary,
    };
    use hull_core::{
        CommandId, ContentHash, ProjectId, ProjectRelativePath, RunId, SeatId, ToolOutcome,
    };
    use hull_store::{ProjectMutationSnapshot, ProjectMutationSnapshotState, Store, StoreError};
    use std::collections::BTreeMap;
    use tempfile::TempDir;

    #[test]
    fn unsettled_patch_recovery_closes_parent_operation_admission() {
        let directory = TempDir::new().unwrap();
        let store = Store::open(directory.path().join("hull.sqlite3")).unwrap();
        let project = ProjectId::new();
        store
            .create_project(CommandId::new(), project, "patch recovery")
            .unwrap();
        let operation = store.begin_project_operation(project).unwrap();
        let operation_ref = operation.as_ref();
        let worker = operation.fork_worker().unwrap();

        let outcome = close_patch_admission_for_recovery(
            worker,
            patch_error("patch_rollback", "recovery journal retained"),
        );
        assert!(matches!(outcome, ToolOutcome::Error { .. }));
        assert!(matches!(
            operation_ref.enter(&store, project),
            Err(StoreError::InvalidOperationPermit)
        ));
        assert!(matches!(
            store.begin_project_operation(project),
            Err(StoreError::RecoveryRequired)
        ));
    }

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

        let existing_mode = std::fs::Permissions::from_mode(0o640);
        let restored =
            write_temporary(temporary.path(), b"restored content", Some(&existing_mode)).unwrap();
        assert_eq!(
            std::fs::metadata(restored).unwrap().permissions().mode() & 0o777,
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

    #[cfg(unix)]
    #[test]
    fn staged_delete_refuses_mode_change_after_recovery_preflight() {
        use std::os::unix::fs::PermissionsExt;

        let temporary = TempDir::new().unwrap();
        let root = temporary.path();
        let target = root.join("created.sh");
        std::fs::write(&target, b"created by patch\n").unwrap();
        std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o644)).unwrap();
        let mut staged = stage_patch(
            root,
            vec![PlannedFileChange {
                path: path("created.sh"),
                before: Some(b"created by patch\n".to_vec()),
                after: None,
                after_mode: None,
                expected_before_mode: Some(0o644),
            }],
        )
        .unwrap();

        let result = install_staged_patch(&mut staged, |_, _| {
            std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o600)).unwrap();
            Ok(())
        });

        assert!(result.is_err());
        assert_eq!(std::fs::read(&target).unwrap(), b"created by patch\n");
        assert_eq!(
            std::fs::metadata(target).unwrap().permissions().mode() & 0o7777,
            0o600
        );
    }

    #[cfg(unix)]
    #[test]
    fn staged_replace_refuses_mode_change_after_preflight() {
        use std::os::unix::fs::PermissionsExt;

        let temporary = TempDir::new().unwrap();
        let root = temporary.path();
        let target = root.join("script.sh");
        std::fs::write(&target, b"before\n").unwrap();
        std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o644)).unwrap();
        let mut staged = stage_patch(
            root,
            vec![PlannedFileChange {
                path: path("script.sh"),
                before: Some(b"before\n".to_vec()),
                after: Some(b"after\n".to_vec()),
                after_mode: None,
                expected_before_mode: Some(0o644),
            }],
        )
        .unwrap();

        let result = install_staged_patch(&mut staged, |_, _| {
            std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o600)).unwrap();
            Ok(())
        });

        assert!(result.is_err());
        assert_eq!(std::fs::read(&target).unwrap(), b"before\n");
        assert_eq!(
            std::fs::metadata(target).unwrap().permissions().mode() & 0o7777,
            0o600
        );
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
                before_mode: None,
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

    #[cfg(unix)]
    #[tokio::test]
    async fn undo_preserves_permission_changes_on_existing_file() {
        use std::os::unix::fs::PermissionsExt;

        let temporary = TempDir::new().unwrap();
        let root = temporary.path().join("project");
        std::fs::create_dir_all(&root).unwrap();
        let target = root.join("script.sh");
        std::fs::write(&target, b"after\n").unwrap();
        std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o600)).unwrap();
        let snapshot = ProjectMutationSnapshot {
            project: ProjectId::new(),
            seat: SeatId::new(),
            run: RunId::new(),
            tool_round: 1,
            root_identity: std::fs::canonicalize(&root)
                .unwrap()
                .to_string_lossy()
                .into_owned(),
            path: path("script.sh"),
            before_exists: true,
            before_bytes: Some(b"before\n".to_vec()),
            before_mode: Some(0o644),
            before_hash: Some(ContentHash::sha256(b"before\n")),
            after_hash: Some(ContentHash::sha256(b"after\n")),
            state: ProjectMutationSnapshotState::Installed,
        };

        let report = restore_project_mutation_snapshots(root, vec![snapshot])
            .await
            .unwrap();

        assert_eq!(report.restored_paths, vec![path("script.sh")]);
        assert_eq!(std::fs::read(&target).unwrap(), b"before\n");
        assert_eq!(
            std::fs::metadata(target).unwrap().permissions().mode() & 0o7777,
            0o600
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
                after_mode: None,
                expected_before_mode: None,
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
        let mut staged = stage_patch(root, changes).unwrap();

        let result = install_staged_patch(&mut staged, |index, change| {
            if index == 2 {
                Err(())
            } else {
                install_one(change)
            }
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
        assert_eq!(
            std::fs::read(root.join("three.txt")).unwrap(),
            b"before three\n"
        );
    }
}
