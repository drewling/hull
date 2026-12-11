use std::{
    collections::{BTreeSet, HashMap},
    fs::File,
    io::{Seek, SeekFrom},
    path::{Path, PathBuf},
};

use thiserror::Error;

use crate::Runtime;
use crate::project_file_write::ProjectFileWriteError;
#[cfg(not(windows))]
use crate::project_file_write::{ProjectMutationTarget as PatchEntry, atomic_replace_project_file};
#[cfg(windows)]
use crate::project_root::{BoundProjectRoot, windows::patch::PatchEntry};
use hull_core::{ContentHash, ProjectId, RunContext, ToolCall, ToolOutcome};
#[cfg(not(windows))]
use std::fs;
#[cfg(any(not(windows), test))]
use std::io::Read as _;
use tokio_util::sync::CancellationToken;

const BEGIN: &str = "*** Begin Patch";
const END: &str = "*** End Patch";
const ADD: &str = "*** Add File: ";
const UPDATE: &str = "*** Update File: ";
const DELETE: &str = "*** Delete File: ";
const END_OF_FILE: &str = "*** End of File";

/// Rewrites each file header's path with `resolve`, leaving the rest of the patch unchanged.
pub(crate) fn map_patch_targets(patch: &str, resolve: impl Fn(&str) -> String) -> String {
    patch
        .split_inclusive('\n')
        .map(|line| {
            let header = [ADD, UPDATE, DELETE]
                .into_iter()
                .find_map(|header| Some((header, line.strip_prefix(header)?)));
            let Some((header, rest)) = header else {
                return line.to_owned();
            };
            let path = rest.trim_end_matches(['\r', '\n']);
            let ending = rest.strip_prefix(path).unwrap_or_default();
            format!("{header}{}{ending}", resolve(path))
        })
        .collect()
}

pub(crate) fn patch_targets_are_absolute(patch: &str) -> bool {
    parse::parse_patch(patch).is_ok_and(|operations| {
        !operations.is_empty()
            && operations.iter().all(|operation| match operation {
                parse::Operation::Add { path, .. }
                | parse::Operation::Update { path, .. }
                | parse::Operation::Delete { path } => Path::new(path).is_absolute(),
            })
    })
}

#[cfg(test)]
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct PlannedFileChange {
    pub(crate) path: String,
    pub(crate) before: Option<Vec<u8>>,
    pub(crate) after: Option<Vec<u8>>,
}

struct StreamPlannedFileChange {
    path: String,
    target: PatchEntry,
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

impl Runtime {
    #[cfg(not(any(unix, windows)))]
    pub(crate) async fn apply_project_patch(
        &self,
        selection: (ProjectId, bool),
        _root: PathBuf,
        run: &RunContext,
        _tool_round: u64,
        _call: &ToolCall,
        cancellation: CancellationToken,
    ) -> ToolOutcome {
        let (project, validated_target) = selection;
        if run.project() != Some(project) && !validated_target {
            return patch_error("project_denied", "patch is outside the authorized project");
        }
        if cancellation.is_cancelled() {
            return patch_error("cancelled", "patch was cancelled before it started");
        }
        patch_error(
            "unsupported_platform",
            "project file patches are unavailable on this platform",
        )
    }

    #[cfg(any(unix, windows))]
    #[expect(
        clippy::too_many_lines,
        reason = "Patch validation and the ordered application of file mutations share one transaction."
    )]
    pub(crate) async fn apply_project_patch(
        &self,
        selection: (ProjectId, bool),
        _root: PathBuf,
        run: &RunContext,
        tool_round: u64,
        call: &ToolCall,
        cancellation: CancellationToken,
    ) -> ToolOutcome {
        let (project, validated_target) = selection;
        if run.project() != Some(project) && !validated_target {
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
                self, project, run.owner, run.run, tool_round, path,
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
        let whole_file_reads: std::collections::HashSet<String> = receipts
            .iter()
            .filter(|(_, receipt)| receipt.page_range.is_none())
            .map(|(path, _)| path.clone())
            .collect();
        #[cfg(unix)]
        let root = _root;
        #[cfg(windows)]
        let root = match self.patch_roots(project).await {
            Ok(roots) => roots,
            Err(_) => {
                return patch_error(
                    "invalid_project_root",
                    "the registered project root is unavailable",
                );
            }
        };
        let planned = match validate_project_patch(root, patch.to_owned(), receipts).await {
            Ok(planned) => planned,
            Err(error) => return error,
        };
        if cancellation.is_cancelled() {
            return patch_error("cancelled", "patch was cancelled before any files changed");
        }

        let mutation_lock = self.inner.project_mutation_lock.clone();
        for change in &planned {
            crate::project_edit::invalidate_read(self, project, run.owner, run.run, &change.path);
        }
        let planned_count = planned.len();
        let runtime = self.clone();
        let (owner, run_id) = (run.owner, run.run);
        let result = self.blocking_call(move || {
            let _mutation = mutation_lock
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if cancellation.is_cancelled() {
                return Ok(Ok(patch_error(
                    "cancelled",
                    "patch was cancelled before installation",
                )));
            }
            if let Some((path, holder)) = planned.iter().find_map(|change| {
                target_identity(&change.target)
                    .and_then(|identity| runtime.file_claim_holder(identity, owner))
                    .map(|holder| (change.path.as_str(), holder))
            }) {
                return Ok(Err((path.to_owned(), holder)));
            }
            let mut applied = Vec::with_capacity(planned_count);
            for change in planned {
                if cancellation.is_cancelled() {
                    return Ok(Ok(patch_error(
                        "cancelled",
                        &partial_patch_message("patch was cancelled", &applied),
                    )));
                }
                let identity = target_identity(&change.target);
                match install_patch_entry(
                    &change.target,
                    change.before_hash.as_ref(),
                    change.after,
                ) {
                    Ok(new_hash) => {
                        if let Some(identity) = identity {
                            runtime.record_file_saved(identity, owner, new_hash.clone());
                        }
                        if let (Some(identity), Some(hash)) =
                            (identity, new_hash.filter(|_| whole_file_reads.contains(&change.path)))
                        {
                            // The agent saw the whole file and wrote this content, so it may patch again.
                            crate::project_edit::record_read(
                                &runtime,
                                (project, owner, run_id, tool_round, change.path.clone()),
                                crate::project_edit::ReadReceipt {
                                    hash,
                                    page_range: None,
                                    identity: identity.clone(),
                                },
                            );
                        }
                        applied.push(change.path);
                    }
                    Err(ProjectFileWriteError::Conflict) => {
                        return Ok(Ok(patch_error(
                            "patch_conflict",
                            &partial_patch_message(
                                &format!("{} changed before installation", change.path),
                                &applied,
                            ),
                        )));
                    }
                    Err(ProjectFileWriteError::InvalidPath) => {
                        return Ok(Ok(patch_error(
                            "patch_install_failed",
                            &partial_patch_message(
                                &format!("invalid path {}", change.path),
                                &applied,
                            ),
                        )));
                    }
                    Err(ProjectFileWriteError::Io) => {
                        return Ok(Ok(patch_error(
                            "patch_install_failed",
                            &format!(
                                "could not complete patch for {}. Confirmed installed files: {}",
                                change.path,
                                confirmed_patch_paths(&applied)
                            ),
                        )));
                    }
                    Err(ProjectFileWriteError::UnsupportedPlatform) => {
                        return Ok(Ok(patch_error(
                            "unsupported_platform",
                            "project file patches are unavailable on this platform",
                        )));
                    }
                }
            }
            Ok(Ok(crate::tools::tool_success(format!(
                "Applied patch to {planned_count} project files."
            ))))
        }).await;
        match result {
            Ok(Ok(outcome)) => outcome,
            Ok(Err((path, holder))) => patch_error(
                "file_claimed",
                &format!("{path}: {}", self.file_claim_message(holder).await),
            ),
            Err(_) => patch_error("patch_install_failed", "patch worker failed"),
        }
    }
}

#[cfg(windows)]
impl Runtime {
    async fn patch_roots(&self, project: ProjectId) -> Result<PatchRoot, crate::RuntimeError> {
        let primary = self.bound_project_root(project).await?;
        let folders = self.project_folders(project).await?;
        if primary.path() != folders.root() {
            return Err(crate::RuntimeError::ProjectRootChanged);
        }
        let added = folders
            .folders()
            .skip(1)
            .map(|folder| folder.root.clone())
            .collect::<Vec<_>>();
        let mut roots = self
            .blocking_call(move || {
                added
                    .into_iter()
                    .map(|path| BoundProjectRoot::open(path).map(std::sync::Arc::new))
                    .collect::<Result<Vec<_>, _>>()
            })
            .await?;
        roots.insert(0, primary);
        Ok(roots)
    }
}

#[cfg(not(windows))]
type PatchRoot = PathBuf;
#[cfg(windows)]
type PatchRoot = Vec<std::sync::Arc<BoundProjectRoot>>;

#[cfg(not(windows))]
fn target_identity(
    target: &PatchEntry,
) -> Option<&crate::project_file_write::ProjectMutationEntryIdentity> {
    Some(&target.identity)
}

#[cfg(windows)]
fn target_identity(
    target: &PatchEntry,
) -> Option<&crate::project_file_write::ProjectMutationEntryIdentity> {
    target.identity()
}

#[cfg(not(windows))]
fn install_patch_entry(
    target: &PatchEntry,
    before: Option<&ContentHash>,
    after: Option<File>,
) -> Result<Option<ContentHash>, ProjectFileWriteError> {
    atomic_replace_project_file(target, before, after)
}

#[cfg(windows)]
fn install_patch_entry(
    target: &PatchEntry,
    before: Option<&ContentHash>,
    after: Option<File>,
) -> Result<Option<ContentHash>, ProjectFileWriteError> {
    target.install(before, after)
}

async fn validate_project_patch(
    root: PatchRoot,
    patch: String,
    receipts: HashMap<String, crate::project_edit::ReadReceipt>,
) -> Result<Vec<StreamPlannedFileChange>, ToolOutcome> {
    match tokio::task::spawn_blocking(move || {
        #[cfg(not(windows))]
        let mut seen_targets = std::collections::HashSet::new();
        plan_patch_with_after(
            &patch,
            |path| {
                #[cfg(windows)]
                {
                    read_project_file_in_roots(&root, path)
                }
                #[cfg(not(windows))]
                {
                    read_project_file(&root, path)
                }
            },
            |operation, target, before| {
                match operation {
                    Operation::Update { path, hunks } => {
                        let receipt = receipts.get(path).ok_or(ApplyPatchError::InvalidContext)?;
                        let source = before.ok_or(ApplyPatchError::InvalidFileState)?;
                        if ContentHash::sha256(source) != receipt.hash {
                            return Err(ApplyPatchError::StaleRead);
                        }
                        if target_identity(target) != Some(&receipt.identity) {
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
                        if target_identity(target) != Some(&receipt.identity) {
                            return Err(ApplyPatchError::StaleRead);
                        }
                    }
                    Operation::Add { .. } => {}
                }
                spool_patch_after(operation, before)
            },
            |path, target, before, after, _changes: &[StreamPlannedFileChange]| {
                #[cfg(not(windows))]
                if !seen_targets.insert(target.identity.clone()) {
                    return Err(ApplyPatchError::DuplicatePath);
                }
                #[cfg(windows)]
                for change in _changes {
                    if target
                        .overlaps(&change.target)
                        .map_err(|_| ApplyPatchError::FilesystemFailure)?
                    {
                        return Err(ApplyPatchError::DuplicatePath);
                    }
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
    mut read_file: impl FnMut(&str) -> Result<Option<Vec<u8>>, ApplyPatchError>,
) -> Result<Vec<PlannedFileChange>, ApplyPatchError> {
    plan_patch_with_after(
        patch_text,
        |path| read_file(path).map(|before| ((), before)),
        |operation, (), before| spool_patch_after(operation, before),
        |path, (), before, after, _| {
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

fn plan_patch_with_after<Entry, T, U>(
    patch_text: &str,
    mut read_file: impl FnMut(&str) -> Result<(Entry, Option<Vec<u8>>), ApplyPatchError>,
    mut build_after: impl FnMut(
        &Operation,
        &Entry,
        Option<&[u8]>,
    ) -> Result<Option<PlannedAfter<T>>, ApplyPatchError>,
    mut keep_change: impl FnMut(
        String,
        Entry,
        Option<Vec<u8>>,
        Option<PlannedAfter<T>>,
        &[U],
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
        let (target, before) = read_file(&path)?;
        match operation {
            Operation::Add { .. } if before.is_some() => {
                return Err(ApplyPatchError::InvalidFileState);
            }
            Operation::Update { .. } | Operation::Delete { .. } if before.is_none() => {
                return Err(ApplyPatchError::InvalidFileState);
            }
            _ => {}
        }
        let after = build_after(&operation, &target, before.as_deref())?;
        changes.push(keep_change(path, target, before, after, &changes)?);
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

#[cfg(not(windows))]
fn read_project_file(
    root: &Path,
    path: &str,
) -> Result<(PatchEntry, Option<Vec<u8>>), ApplyPatchError> {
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
    let before = read_project_target(&target)?;
    Ok((target, before))
}

#[cfg(windows)]
fn read_project_file_in_roots(
    roots: &[std::sync::Arc<BoundProjectRoot>],
    path: &str,
) -> Result<(PatchEntry, Option<Vec<u8>>), ApplyPatchError> {
    let requested = Path::new(path);
    let (root, relative) = if requested.is_absolute() {
        roots
            .iter()
            .filter_map(|root| {
                requested
                    .strip_prefix(root.path())
                    .ok()
                    .map(|relative| (root, relative))
            })
            .max_by_key(|(root, _)| root.path().components().count())
            .ok_or(ApplyPatchError::InvalidPath)?
    } else {
        (
            roots.first().ok_or(ApplyPatchError::InvalidPath)?,
            requested,
        )
    };
    let relative = relative.to_str().ok_or(ApplyPatchError::InvalidPath)?;
    let portable = relative.replace('\\', "/");
    read_project_file(root, &portable)
}

#[cfg(windows)]
fn read_project_file(
    root: &BoundProjectRoot,
    path: &str,
) -> Result<(PatchEntry, Option<Vec<u8>>), ApplyPatchError> {
    let relative =
        hull_core::ProjectRelativePath::new(path).map_err(|_| ApplyPatchError::InvalidPath)?;
    PatchEntry::read(root, &relative).map_err(|error| match error.kind() {
        std::io::ErrorKind::NotFound => ApplyPatchError::MissingParentDirectory,
        std::io::ErrorKind::InvalidInput | std::io::ErrorKind::InvalidData => {
            ApplyPatchError::InvalidPath
        }
        _ => ApplyPatchError::FilesystemFailure,
    })
}

#[cfg(not(windows))]
fn read_project_target(target: &PatchEntry) -> Result<Option<Vec<u8>>, ApplyPatchError> {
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
    #[cfg(windows)]
    let root = &BoundProjectRoot::open(root.to_owned()).unwrap();
    let mut applied = Vec::with_capacity(changes.len());
    for change in changes {
        if cancelled() {
            return Err(patch_error(
                "cancelled",
                &partial_patch_message("patch was cancelled", &applied),
            ));
        }
        let (target, _) = read_project_file(root, &change.path).map_err(|_| {
            patch_error(
                "patch_install_failed",
                &partial_patch_message(&format!("invalid path {}", change.path), &applied),
            )
        })?;
        let expected_hash = change.before.as_deref().map(ContentHash::sha256);
        let after = change.after.as_ref().map(|bytes| {
            use std::io::Write as _;
            let mut spool = tempfile::tempfile().unwrap();
            spool.write_all(bytes).unwrap();
            spool.rewind().unwrap();
            spool
        });
        match install_patch_entry(&target, expected_hash.as_ref(), after) {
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
            Err(ProjectFileWriteError::UnsupportedPlatform) => {
                return Err(patch_error(
                    "unsupported_platform",
                    "project file patches are unavailable on this platform",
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
