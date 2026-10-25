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
    old: Vec<String>,
    new: Vec<String>,
    end_of_file: bool,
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
        let root_for_validation = root.clone();
        let patch = patch.to_owned();
        let planned = match tokio::task::spawn_blocking(move || {
            let root =
                fs::canonicalize(root_for_validation).map_err(|_| ApplyPatchError::InvalidPath)?;
            validate_patch(&patch, |path| read_project_file(&root, path))
        })
        .await
        {
            Ok(Ok(planned)) => planned,
            Ok(Err(error)) => return patch_error("invalid_patch", &error.to_string()),
            Err(_) => return patch_error("patch_failed", "patch validation could not complete"),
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
        let root_for_stage = root.clone();
        let staged = match tokio::task::spawn_blocking(move || {
            stage_patch(&root_for_stage, planned)
        })
        .await
        {
            Ok(Ok(staged)) => staged,
            Ok(Err(error)) => {
                self.discard_patch_captures(project, context, &captures)
                    .await;
                return patch_error("patch_failed", &error.to_string());
            }
            Err(_) => {
                self.discard_patch_captures(project, context, &captures)
                    .await;
                return patch_error("patch_failed", "patch staging could not complete");
            }
        };
        if cancellation.is_cancelled() {
            cleanup_stages(&staged);
            self.discard_patch_captures(project, context, &captures)
                .await;
            return patch_error("cancelled", "patch was cancelled before any files changed");
        }

        let cancellation_for_install = cancellation.clone();
        let (staged, install_result) = match tokio::task::spawn_blocking(move || {
            let mut staged = staged;
            let result = install_staged_patch(&mut staged, |_, _| {
                if cancellation_for_install.is_cancelled() {
                    Err(())
                } else {
                    Ok(())
                }
            });
            (staged, result)
        })
        .await
        {
            Ok(result) => result,
            Err(_) => {
                self.discard_patch_captures(project, context, &captures)
                    .await;
                return patch_error("patch_failed", "patch installation could not complete");
            }
        };
        if let Err(failure) = install_result {
            self.discard_patch_captures(project, context, &captures)
                .await;
            return install_failure_outcome(failure);
        }

        let after_images = staged
            .iter()
            .map(|item| ProjectMutationAfterImage {
                path: item.change.path.clone(),
                after_hash: item.change.after.as_deref().map(ContentHash::sha256),
            })
            .collect::<Vec<_>>();
        if cancellation.is_cancelled() {
            let rollback_failed_paths =
                tokio::task::spawn_blocking(move || rollback_staged_patch(&staged)).await;
            self.discard_patch_captures(project, context, &captures)
                .await;
            return match rollback_failed_paths {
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
                Err(_) => patch_error(
                    "patch_rollback",
                    "patch was cancelled; rollback could not be verified",
                ),
            };
        }
        let run = context.run.run;
        let seat = context.fence().seat;
        let tool_round = context.tool_round;
        let fence = context.fence();
        let completion = self
            .store_call(move |store| {
                store.complete_project_mutation_snapshots(
                    project,
                    run,
                    seat,
                    tool_round,
                    &after_images,
                    fence,
                )
            })
            .await;
        if completion.is_err() {
            let rollback_failed_paths =
                tokio::task::spawn_blocking(move || rollback_staged_patch(&staged)).await;
            self.discard_patch_captures(project, context, &captures)
                .await;
            let reason = match rollback_failed_paths {
                Ok(paths) if paths.is_empty() => "all changed files were restored".to_owned(),
                Ok(paths) => format!("rollback could not restore: {}", display_paths(&paths)),
                Err(_) => "rollback could not be verified".to_owned(),
            };
            return patch_error("patch_rollback", &reason);
        }

        ToolOutcome::Success {
            content: vec![ContentBlock::Text {
                text: format!("Applied patch to {} project files.", staged.len()),
            }],
        }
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

fn patch_error(code: &str, message: &str) -> ToolOutcome {
    ToolOutcome::Error {
        code: code.to_owned(),
        message: message.to_owned(),
    }
}

fn install_failure_outcome(failure: InstallFailure) -> ToolOutcome {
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
    patch: &str,
    mut read_file: impl FnMut(&ProjectRelativePath) -> Result<Option<Vec<u8>>, ApplyPatchError>,
) -> Result<Vec<PlannedFileChange>, ApplyPatchError> {
    if patch.len() as u64 > MAX_BEFORE_IMAGE_BYTES {
        return Err(ApplyPatchError::PatchTooLarge);
    }
    let operations = parse_patch(patch)?;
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

fn parse_patch(patch: &str) -> Result<Vec<Operation>, ApplyPatchError> {
    let mut lines: Vec<&str> = patch.lines().collect();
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
                        old: Vec::new(),
                        new: Vec::new(),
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
                        " " => {
                            hunk.old.push(body.to_owned());
                            hunk.new.push(body.to_owned());
                        }
                        "-" => hunk.old.push(body.to_owned()),
                        "+" => hunk.new.push(body.to_owned()),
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
        let starts: Vec<usize> = if hunk.old.is_empty() {
            vec![section_start.min(lines.len())]
        } else if hunk.old.len() > lines.len().saturating_sub(section_start) {
            Vec::new()
        } else {
            (section_start..=lines.len() - hunk.old.len())
                .filter(|start| {
                    lines[*start..*start + hunk.old.len()]
                        .iter()
                        .map(|line| line.text.as_str())
                        .eq(hunk.old.iter().map(String::as_str))
                })
                .collect()
        };
        if starts.len() != 1 {
            return Err(ApplyPatchError::InvalidContext);
        }
        let start = starts[0];
        if hunk.end_of_file && start + hunk.old.len() != lines.len() {
            return Err(ApplyPatchError::InvalidContext);
        }
        let end = start + hunk.old.len();
        let old_endings = lines[start..end]
            .iter()
            .map(|line| line.ending.clone())
            .collect::<Vec<_>>();
        let inherited_final_ending = old_endings.last().cloned().or_else(|| {
            (end == lines.len())
                .then(|| lines.last().map(|line| line.ending.clone()))
                .flatten()
        });
        let mut replacement = hunk
            .new
            .iter()
            .map(|text| SourceLine {
                text: text.clone(),
                ending: newline.to_owned(),
            })
            .collect::<Vec<_>>();
        if let (Some(last), Some(ending)) = (replacement.last_mut(), inherited_final_ending) {
            last.ending = ending;
        }
        lines.splice(start..end, replacement);
        cursor = start + hunk.new.len();
    }

    let result = lines
        .into_iter()
        .map(|line| format!("{}{}", line.text, line.ending))
        .collect::<String>();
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
        let file = match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(_) => return Err(ApplyPatchError::FilesystemFailure),
        };
        let result = (|| {
            file.write_all(bytes)?;
            file.sync_all()?;
            if let Some(permissions) = permissions {
                fs::set_permissions(&path, permissions.clone())?;
            }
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
    if read_project_file_from_target(&staged.target).map_err(|()| ())? != staged.change.before {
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
    let current = match read_project_file_from_target(&staged.target) {
        Ok(current) => current,
        Err(()) => return false,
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
            if fs::rename(temporary, &staged.target).is_err() {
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
        ApplyPatchError, PlannedFileChange, install_one, install_staged_patch, stage_patch,
        validate_patch,
    };
    use hull_core::ProjectRelativePath;
    use std::collections::BTreeMap;

    fn path(value: &str) -> ProjectRelativePath {
        ProjectRelativePath::new(value.to_owned()).unwrap()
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
    fn section_context_selects_the_intended_hunk_and_keeps_mixed_endings() {
        let original =
            b"fn first() {\r\n  target\n}\r\nfn second() {\r\n  target\r\n}\r\n".to_vec();
        let patch = "*** Begin Patch\n*** Update File: note.txt\n@@ fn second() {\n-  target\n+  changed\n*** End Patch";

        let changes = validate_patch(patch, |_| Ok(Some(original))).unwrap();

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
