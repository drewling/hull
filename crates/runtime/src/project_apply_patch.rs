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
use hull_store::{ProjectMutationAfterImage, ProjectMutationCapture, StoreError};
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

#[derive(Clone, Copy)]
enum PatchCaptureDisposition {
    DiscardNew,
    PreservePending,
}

struct PatchFailure {
    outcome: ToolOutcome,
    capture_disposition: PatchCaptureDisposition,
}

impl PatchFailure {
    fn safe_to_discard(outcome: ToolOutcome) -> Self {
        Self {
            outcome,
            capture_disposition: PatchCaptureDisposition::DiscardNew,
        }
    }

    fn uncertain(outcome: ToolOutcome) -> Self {
        Self {
            outcome,
            capture_disposition: PatchCaptureDisposition::PreservePending,
        }
    }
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
        stage_and_install_patch(&root, planned, CancellationToken::new())
            .await
            .map_err(|failure| tool_outcome_message(failure.outcome))?;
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

        let captures = match self
            .capture_patch_snapshots(project, &root, context, &planned)
            .await
        {
            Ok(captures) => captures,
            Err(error) => return patch_error("snapshot_failed", &error),
        };
        let staged = match stage_and_install_patch(&root, planned, cancellation.clone()).await {
            Ok(staged) => staged,
            Err(failure) => {
                return self
                    .finish_patch_failure(project, context, &captures, failure)
                    .await;
            }
        };
        if cancellation.is_cancelled() {
            let failure = rollback_cancelled_patch(staged).await;
            return self
                .finish_patch_failure(project, context, &captures, failure)
                .await;
        }
        if let Err(error) = self
            .complete_patch_snapshots(project, context, &staged)
            .await
        {
            let failure = rollback_after_snapshot_completion_failure(staged, error).await;
            return self
                .finish_patch_failure(project, context, &captures, failure)
                .await;
        }

        ToolOutcome::Success {
            content: vec![ContentBlock::Text {
                text: format!("Applied patch to {} project files.", staged.len()),
            }],
        }
    }

    async fn complete_patch_snapshots(
        &self,
        project: ProjectId,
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
        self.store_call(move |store| {
            store.complete_project_mutation_snapshots(
                project,
                run,
                seat,
                tool_round,
                &after_images,
                fence,
            )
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

    async fn finish_patch_failure(
        &self,
        project: ProjectId,
        context: &ProjectMutationContext,
        captures: &[CapturedSnapshot],
        failure: PatchFailure,
    ) -> ToolOutcome {
        if matches!(
            failure.capture_disposition,
            PatchCaptureDisposition::DiscardNew
        ) {
            self.discard_patch_captures(project, context, captures)
                .await;
        }
        failure.outcome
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
) -> Result<Vec<StagedChange>, PatchFailure> {
    let root_for_stage = root.to_path_buf();
    let staged =
        match tokio::task::spawn_blocking(move || stage_patch(&root_for_stage, planned)).await {
            Ok(Ok(staged)) => staged,
            Ok(Err(error)) => {
                return Err(PatchFailure::safe_to_discard(patch_error(
                    "patch_failed",
                    &error.to_string(),
                )));
            }
            Err(_) => {
                return Err(PatchFailure::safe_to_discard(patch_error(
                    "patch_failed",
                    "patch staging could not complete",
                )));
            }
        };
    if cancellation.is_cancelled() {
        cleanup_stages(&staged);
        return Err(PatchFailure::safe_to_discard(patch_error(
            "cancelled",
            "patch was cancelled before any files changed",
        )));
    }
    let (staged, result) = tokio::task::spawn_blocking(move || {
        let mut staged = staged;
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
        PatchFailure::uncertain(patch_error(
            "patch_failed",
            "patch installation could not complete; filesystem state could not be verified",
        ))
    })?;
    result.map_err(|failure| install_patch_failure(&failure))?;
    Ok(staged)
}

fn install_patch_failure(failure: &InstallFailure) -> PatchFailure {
    let rollback_verified = failure.rollback_failed_paths.is_empty();
    let outcome = install_failure_outcome(failure);
    if rollback_verified {
        PatchFailure::safe_to_discard(outcome)
    } else {
        PatchFailure::uncertain(outcome)
    }
}

async fn rollback_cancelled_patch(staged: Vec<StagedChange>) -> PatchFailure {
    match rollback_staged_patch_async(staged).await {
        Ok(paths) if paths.is_empty() => PatchFailure::safe_to_discard(patch_error(
            "cancelled",
            "patch was cancelled and all changed files were restored",
        )),
        Ok(paths) => PatchFailure::uncertain(patch_error(
            "patch_rollback",
            &format!(
                "patch was cancelled; rollback could not restore: {}",
                display_paths(&paths)
            ),
        )),
        Err(()) => PatchFailure::uncertain(patch_error(
            "patch_rollback",
            "patch was cancelled; rollback could not be verified",
        )),
    }
}

async fn rollback_after_snapshot_completion_failure(
    staged: Vec<StagedChange>,
    completion_error: String,
) -> PatchFailure {
    match rollback_staged_patch_async(staged).await {
        Ok(paths) if paths.is_empty() => {
            PatchFailure::safe_to_discard(patch_error("snapshot_failed", &completion_error))
        }
        Ok(paths) => PatchFailure::uncertain(patch_error(
            "patch_rollback",
            &format!(
                "snapshot completion failed: {completion_error}; rollback could not restore: {}",
                display_paths(&paths)
            ),
        )),
        Err(()) => PatchFailure::uncertain(patch_error(
            "patch_rollback",
            &format!(
                "snapshot completion failed: {completion_error}; rollback could not be verified"
            ),
        )),
    }
}

async fn rollback_staged_patch_async(
    staged: Vec<StagedChange>,
) -> Result<Vec<ProjectRelativePath>, ()> {
    tokio::task::spawn_blocking(move || rollback_staged_patch(&staged))
        .await
        .map_err(|_| ())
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
    patch_error("patch_install_failed", &message)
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
    let mut staged = Vec::with_capacity(changes.len());
    for change in changes {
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
                    write_temporary(target.parent().unwrap_or(root), bytes, permissions.as_ref())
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
        ApplyPatchError, MAX_BEFORE_IMAGE_BYTES, PatchCaptureDisposition, PlannedFileChange,
        create_private_temp_file, install_one, install_patch_failure, install_staged_patch,
        read_project_file, restore_project_mutation_snapshots,
        rollback_after_snapshot_completion_failure, rollback_cancelled_patch, stage_patch,
        validate_patch, write_temporary,
    };
    use crate::project_mutation::ProjectMutationContext;
    use hull_core::{
        AttemptId, ContentHash, ProjectId, ProjectRelativePath, RunId, SeatId, TaskId,
    };
    use hull_store::{ProjectMutationSnapshot, ProjectMutationSnapshotState};
    use std::collections::BTreeMap;
    use std::path::Path;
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

    #[derive(Clone, Copy)]
    enum UncertainFailurePath {
        Install,
        Cancellation,
        SnapshotCompletion,
    }

    async fn assert_uncertain_rollback_preserves_captures(
        root: &Path,
        failure_path: UncertainFailurePath,
    ) {
        let project_root = root.join("project");
        std::fs::create_dir_all(&project_root).unwrap();
        std::fs::write(project_root.join("first.txt"), b"before first").unwrap();
        std::fs::write(project_root.join("second.txt"), b"before second").unwrap();

        let runtime = crate::tests::test_runtime(root);
        let project = ProjectId::new();
        let seat = SeatId::new();
        let task = TaskId::new();
        let run = RunId::new();
        let attempt = AttemptId::new();
        let (run_context, operation) =
            crate::tests::project_file_tools::seed_project_mutation_conflict_run(
                &runtime, project, seat, task, run, attempt,
            )
            .await;
        let context = ProjectMutationContext::new(run_context, 1, operation.reference()).unwrap();
        let planned = vec![
            PlannedFileChange {
                path: path("first.txt"),
                before: Some(b"before first".to_vec()),
                after: Some(b"after first".to_vec()),
            },
            PlannedFileChange {
                path: path("second.txt"),
                before: Some(b"before second".to_vec()),
                after: Some(b"after second".to_vec()),
            },
        ];
        let captures = runtime
            .capture_patch_snapshots(project, &project_root, &context, &planned)
            .await
            .unwrap();
        let failure = match failure_path {
            UncertainFailurePath::Install => {
                let mut staged = stage_patch(&project_root, planned).unwrap();
                let install_failure = install_staged_patch(&mut staged, |index, _| {
                    if index == 1 {
                        std::fs::write(project_root.join("first.txt"), b"external edit").unwrap();
                        Err(())
                    } else {
                        Ok(())
                    }
                })
                .unwrap_err();
                assert!(!install_failure.rollback_failed_paths.is_empty());
                install_patch_failure(&install_failure)
            }
            UncertainFailurePath::Cancellation | UncertainFailurePath::SnapshotCompletion => {
                let mut staged = stage_patch(&project_root, planned).unwrap();
                assert!(install_staged_patch(&mut staged, |_, _| Ok(())).is_ok());
                std::fs::write(project_root.join("first.txt"), b"external edit").unwrap();
                match failure_path {
                    UncertainFailurePath::Cancellation => rollback_cancelled_patch(staged).await,
                    UncertainFailurePath::SnapshotCompletion => {
                        rollback_after_snapshot_completion_failure(
                            staged,
                            "injected snapshot completion failure".to_owned(),
                        )
                        .await
                    }
                    UncertainFailurePath::Install => unreachable!(),
                }
            }
        };
        assert!(matches!(
            &failure.capture_disposition,
            PatchCaptureDisposition::PreservePending
        ));
        runtime
            .finish_patch_failure(project, &context, &captures, failure)
            .await;

        let fence = context.fence();
        let snapshots = runtime
            .store_call(move |store| store.project_mutation_snapshots(project, run, seat, 1, fence))
            .await
            .unwrap();
        assert_eq!(snapshots.len(), 2);
        assert!(snapshots.iter().all(|snapshot| {
            snapshot.state == ProjectMutationSnapshotState::Pending
                && snapshot.before_bytes.is_some()
        }));
    }

    #[tokio::test]
    async fn uncertain_install_cancellation_and_snapshot_rollbacks_preserve_captures() {
        let install_root = TempDir::new().unwrap();
        assert_uncertain_rollback_preserves_captures(
            install_root.path(),
            UncertainFailurePath::Install,
        )
        .await;

        let cancellation_root = TempDir::new().unwrap();
        assert_uncertain_rollback_preserves_captures(
            cancellation_root.path(),
            UncertainFailurePath::Cancellation,
        )
        .await;

        let completion_root = TempDir::new().unwrap();
        assert_uncertain_rollback_preserves_captures(
            completion_root.path(),
            UncertainFailurePath::SnapshotCompletion,
        )
        .await;
    }

    #[tokio::test]
    async fn verified_patch_rollback_discards_only_new_captures() {
        let root = TempDir::new().unwrap();
        let project_root = root.path().join("project");
        std::fs::create_dir_all(&project_root).unwrap();
        std::fs::write(project_root.join("first.txt"), b"before first").unwrap();
        std::fs::write(project_root.join("second.txt"), b"before second").unwrap();

        let runtime = crate::tests::test_runtime(root.path());
        let project = ProjectId::new();
        let seat = SeatId::new();
        let task = TaskId::new();
        let run = RunId::new();
        let attempt = AttemptId::new();
        let (run_context, operation) =
            crate::tests::project_file_tools::seed_project_mutation_conflict_run(
                &runtime, project, seat, task, run, attempt,
            )
            .await;
        let context = ProjectMutationContext::new(run_context, 1, operation.reference()).unwrap();
        let first_path = path("first.txt");
        let fence = context.fence();
        let first_path_for_store = first_path.clone();
        let root_for_store = project_root.clone();
        runtime
            .store_call(move |store| {
                store.capture_project_mutation_before(
                    root_for_store,
                    project,
                    run,
                    seat,
                    1,
                    &first_path_for_store,
                    fence,
                )
            })
            .await
            .unwrap();

        let planned = vec![
            PlannedFileChange {
                path: first_path.clone(),
                before: Some(b"before first".to_vec()),
                after: Some(b"after first".to_vec()),
            },
            PlannedFileChange {
                path: path("second.txt"),
                before: Some(b"before second".to_vec()),
                after: Some(b"after second".to_vec()),
            },
        ];
        let captures = runtime
            .capture_patch_snapshots(project, &project_root, &context, &planned)
            .await
            .unwrap();
        assert!(!captures[0].capture.newly_captured);
        assert!(captures[1].capture.newly_captured);

        let mut staged = stage_patch(&project_root, planned).unwrap();
        let install_failure =
            install_staged_patch(
                &mut staged,
                |index, _| {
                    if index == 1 { Err(()) } else { Ok(()) }
                },
            )
            .unwrap_err();
        assert!(install_failure.rollback_failed_paths.is_empty());
        let failure = install_patch_failure(&install_failure);
        assert!(matches!(
            &failure.capture_disposition,
            PatchCaptureDisposition::DiscardNew
        ));
        runtime
            .finish_patch_failure(project, &context, &captures, failure)
            .await;

        let fence = context.fence();
        let snapshots = runtime
            .store_call(move |store| store.project_mutation_snapshots(project, run, seat, 1, fence))
            .await
            .unwrap();
        assert_eq!(snapshots.len(), 1);
        assert_eq!(snapshots[0].path, first_path);
        assert_eq!(snapshots[0].state, ProjectMutationSnapshotState::Pending);
        assert_eq!(
            snapshots[0].before_bytes.as_deref(),
            Some(&b"before first"[..])
        );
    }
}
