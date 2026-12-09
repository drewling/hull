//! Path-based target resolution with directory-anchored mutations for project files.
use crate::{Runtime, project_mutation};
use hull_core::{ContentHash, ProjectId, ToolCall, ToolOutcome};
#[cfg(unix)]
use std::{
    ffi::CString,
    fs::{self, File, OpenOptions},
    io,
    os::unix::{
        ffi::OsStrExt,
        fs::{MetadataExt, OpenOptionsExt},
    },
};
use std::{
    io::Read,
    path::{Path, PathBuf},
};
use tokio_util::sync::CancellationToken;

pub(crate) use hull_store::ProjectFileWriteError;

#[cfg(windows)]
mod windows;

#[cfg(windows)]
pub(crate) use crate::project_root::windows::WindowsClaimIdentity as ProjectMutationEntryIdentity;

#[cfg(not(windows))]
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub(crate) struct ProjectMutationEntryIdentity {
    pub(crate) parent_device: u64,
    pub(crate) parent_inode: u64,
    pub(crate) leaf_name_hex: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct ProjectMutationTarget {
    pub(crate) absolute_path: PathBuf,
    pub(crate) display_path: String,
    pub(crate) identity: ProjectMutationEntryIdentity,
    #[cfg(windows)]
    pub(crate) project_root: PathBuf,
}

#[cfg(unix)]
pub(crate) fn resolve_project_mutation_target(
    root: &Path,
    raw_path: &str,
    create_parent: bool,
) -> Result<ProjectMutationTarget, ProjectFileWriteError> {
    if raw_path.is_empty() || raw_path.as_bytes().contains(&0) {
        return Err(ProjectFileWriteError::InvalidPath);
    }
    let requested = Path::new(raw_path);
    let candidate = if requested.is_absolute() {
        requested.to_path_buf()
    } else {
        let root = fs::canonicalize(root).map_err(|_| ProjectFileWriteError::InvalidPath)?;
        if !root.is_dir() {
            return Err(ProjectFileWriteError::InvalidPath);
        }
        root.join(requested)
    };
    let absolute_path = resolve_target_path(&candidate, create_parent, 0)?;
    let parent = absolute_path
        .parent()
        .ok_or(ProjectFileWriteError::InvalidPath)?;
    let leaf = absolute_path
        .file_name()
        .ok_or(ProjectFileWriteError::InvalidPath)?;
    let metadata = fs::metadata(parent).map_err(|_| ProjectFileWriteError::InvalidPath)?;
    if !metadata.is_dir() {
        return Err(ProjectFileWriteError::InvalidPath);
    }
    let identity = ProjectMutationEntryIdentity {
        parent_device: metadata.dev(),
        parent_inode: metadata.ino(),
        leaf_name_hex: hex(leaf.as_bytes()),
    };
    Ok(ProjectMutationTarget {
        absolute_path,
        display_path: raw_path.to_owned(),
        identity,
    })
}

#[cfg(windows)]
pub(crate) fn resolve_project_mutation_target(
    root: &Path,
    raw_path: &str,
    create_parent: bool,
) -> Result<ProjectMutationTarget, ProjectFileWriteError> {
    if create_parent {
        return Err(ProjectFileWriteError::UnsupportedPlatform);
    }
    let bound = crate::project_root::BoundProjectRoot::open(root.to_owned())
        .map_err(|_| ProjectFileWriteError::InvalidPath)?;
    resolve_bound_project_mutation_target(&bound, raw_path)
}

#[cfg(windows)]
pub(crate) fn resolve_bound_project_mutation_target(
    bound: &crate::project_root::BoundProjectRoot,
    raw_path: &str,
) -> Result<ProjectMutationTarget, ProjectFileWriteError> {
    let relative = hull_core::ProjectRelativePath::new(raw_path)
        .map_err(|_| ProjectFileWriteError::InvalidPath)?;
    let identity = bound
        .existing_file_claim_identity(&relative)
        .map_err(|_| ProjectFileWriteError::InvalidPath)?;
    Ok(ProjectMutationTarget {
        absolute_path: bound.path().join(relative.as_str()),
        display_path: raw_path.to_owned(),
        identity,
        project_root: bound.path().to_path_buf(),
    })
}

#[cfg(not(any(unix, windows)))]
pub(crate) fn resolve_project_mutation_target(
    _root: &Path,
    _raw_path: &str,
    _create_parent: bool,
) -> Result<ProjectMutationTarget, ProjectFileWriteError> {
    Err(ProjectFileWriteError::UnsupportedPlatform)
}

#[cfg(unix)]
fn resolve_target_path(
    candidate: &Path,
    create_parent: bool,
    depth: usize,
) -> Result<PathBuf, ProjectFileWriteError> {
    if depth >= 40 {
        return Err(ProjectFileWriteError::InvalidPath);
    }
    match fs::symlink_metadata(candidate) {
        Ok(metadata) if metadata.file_type().is_symlink() => {
            let link = fs::read_link(candidate).map_err(|_| ProjectFileWriteError::Io)?;
            let target = if link.is_absolute() {
                link
            } else {
                candidate
                    .parent()
                    .ok_or(ProjectFileWriteError::InvalidPath)?
                    .join(link)
            };
            resolve_target_path(&target, create_parent, depth + 1)
        }
        Ok(metadata) if metadata.is_file() => {
            fs::canonicalize(candidate).map_err(|_| ProjectFileWriteError::Io)
        }
        Ok(_) => Err(ProjectFileWriteError::InvalidPath),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            let parent = candidate
                .parent()
                .ok_or(ProjectFileWriteError::InvalidPath)?;
            if create_parent {
                fs::create_dir_all(parent).map_err(|_| ProjectFileWriteError::Io)?;
            }
            let parent =
                fs::canonicalize(parent).map_err(|_| ProjectFileWriteError::InvalidPath)?;
            let leaf = candidate
                .file_name()
                .ok_or(ProjectFileWriteError::InvalidPath)?;
            let target = parent.join(leaf);
            match fs::symlink_metadata(&target) {
                Ok(_) => resolve_target_path(&target, create_parent, depth + 1),
                Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(target),
                Err(_) => Err(ProjectFileWriteError::Io),
            }
        }
        Err(_) => Err(ProjectFileWriteError::Io),
    }
}

#[cfg(unix)]
pub(crate) fn atomic_replace_project_file<R: Read>(
    target: &ProjectMutationTarget,
    expected: Option<&ContentHash>,
    after: Option<R>,
) -> Result<Option<ContentHash>, ProjectFileWriteError> {
    let (parent, leaf) = open_target_parent(target)?;
    hull_store::replace_in_directory(&parent, &leaf, expected, after)
}

#[cfg(windows)]
pub(crate) fn atomic_replace_project_file_for_edit<R: Read>(
    target: &ProjectMutationTarget,
    expected: Option<&ContentHash>,
    after: Option<R>,
) -> Result<Option<ContentHash>, ProjectFileWriteError> {
    let expected = expected.ok_or(ProjectFileWriteError::InvalidPath)?;
    let mut after = after.ok_or(ProjectFileWriteError::InvalidPath)?;
    let relative = hull_core::ProjectRelativePath::new(target.display_path.clone())
        .map_err(|_| ProjectFileWriteError::InvalidPath)?;
    let bound = crate::project_root::BoundProjectRoot::open(target.project_root.clone())
        .map_err(|_| ProjectFileWriteError::InvalidPath)?;
    let actual = bound
        .existing_file_claim_identity(&relative)
        .map_err(|_| ProjectFileWriteError::Conflict)?;
    if actual != target.identity {
        return Ok(None);
    }
    match bound.replace_file_from_reader(&relative, &target.identity, expected, &mut after) {
        Ok(result) => Ok(result),
        Err(error)
            if matches!(
                error.kind(),
                std::io::ErrorKind::InvalidInput
                    | std::io::ErrorKind::InvalidData
                    | std::io::ErrorKind::NotFound
            ) =>
        {
            Err(ProjectFileWriteError::InvalidPath)
        }
        Err(_) => Err(ProjectFileWriteError::Io),
    }
}

#[cfg(not(any(unix, windows)))]
pub(crate) fn atomic_replace_project_file<R: Read>(
    _target: &ProjectMutationTarget,
    _expected: Option<&ContentHash>,
    _after: Option<R>,
) -> Result<Option<ContentHash>, ProjectFileWriteError> {
    Err(ProjectFileWriteError::UnsupportedPlatform)
}

#[cfg(unix)]
fn open_target_parent(
    target: &ProjectMutationTarget,
) -> Result<(File, CString), ProjectFileWriteError> {
    let path = &target.absolute_path;
    let parent = path.parent().ok_or(ProjectFileWriteError::InvalidPath)?;
    let leaf = path.file_name().ok_or(ProjectFileWriteError::InvalidPath)?;
    if hex(leaf.as_bytes()) != target.identity.leaf_name_hex {
        return Err(ProjectFileWriteError::Conflict);
    }
    let mut options = OpenOptions::new();
    options
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC);
    let directory = options
        .open(parent)
        .map_err(|_| ProjectFileWriteError::Conflict)?;
    let metadata = directory
        .metadata()
        .map_err(|_| ProjectFileWriteError::Io)?;
    if metadata.dev() != target.identity.parent_device
        || metadata.ino() != target.identity.parent_inode
    {
        return Err(ProjectFileWriteError::Conflict);
    }
    let leaf = CString::new(leaf.as_bytes()).map_err(|_| ProjectFileWriteError::InvalidPath)?;
    Ok((directory, leaf))
}

#[cfg(unix)]
pub(crate) fn verify_target_identity(
    target: &ProjectMutationTarget,
) -> Result<(), ProjectFileWriteError> {
    let parent = target
        .absolute_path
        .parent()
        .ok_or(ProjectFileWriteError::InvalidPath)?;
    let leaf = target
        .absolute_path
        .file_name()
        .ok_or(ProjectFileWriteError::InvalidPath)?;
    let metadata = fs::metadata(parent).map_err(|_| ProjectFileWriteError::Conflict)?;
    if metadata.dev() != target.identity.parent_device
        || metadata.ino() != target.identity.parent_inode
        || hex(leaf.as_bytes()) != target.identity.leaf_name_hex
    {
        return Err(ProjectFileWriteError::Conflict);
    }
    Ok(())
}

#[cfg(windows)]
pub(crate) fn verify_target_identity(
    target: &ProjectMutationTarget,
) -> Result<(), ProjectFileWriteError> {
    let relative = hull_core::ProjectRelativePath::new(target.display_path.clone())
        .map_err(|_| ProjectFileWriteError::InvalidPath)?;
    let bound = crate::project_root::BoundProjectRoot::open(target.project_root.clone())
        .map_err(|_| ProjectFileWriteError::InvalidPath)?;
    let actual = bound
        .existing_file_claim_identity(&relative)
        .map_err(|_| ProjectFileWriteError::Conflict)?;
    if actual == target.identity {
        Ok(())
    } else {
        Err(ProjectFileWriteError::Conflict)
    }
}

#[cfg(not(any(unix, windows)))]
pub(crate) fn verify_target_identity(
    _target: &ProjectMutationTarget,
) -> Result<(), ProjectFileWriteError> {
    Err(ProjectFileWriteError::UnsupportedPlatform)
}

#[cfg(unix)]
fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

impl Runtime {
    pub(super) async fn project_file_write(
        &self,
        project: ProjectId,
        root: PathBuf,
        run: &hull_core::RunContext,
        call: &ToolCall,
        cancellation: CancellationToken,
    ) -> ToolOutcome {
        if cancellation.is_cancelled() {
            return ToolOutcome::Cancelled;
        }
        let Some(raw_path) = call
            .arguments()
            .get("path")
            .and_then(serde_json::Value::as_str)
        else {
            return ToolOutcome::Error {
                code: "invalid_path".into(),
                message: "file path must be text".into(),
            };
        };
        let raw_path = raw_path.to_owned();
        let file_contents = call.arguments()["content"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        let expected_hash = call.arguments()["expected_hash"]
            .as_str()
            .map(|value| ContentHash::new(value.to_owned()))
            .transpose();
        let Ok(expected_hash) = expected_hash else {
            return ToolOutcome::Error {
                code: "invalid_hash".into(),
                message: "expected content hash is invalid".into(),
            };
        };
        #[cfg(windows)]
        {
            crate::project_edit::invalidate_read(self, project, run.owner, run.run, &raw_path);
            self.create_windows_project_file(
                (project, run.owner),
                root,
                raw_path,
                file_contents,
                expected_hash,
                cancellation,
            )
            .await
        }
        #[cfg(not(windows))]
        {
            let resolve_root = root.clone();
            let resolve_path = raw_path.clone();
            let path = match tokio::task::spawn_blocking(move || {
                crate::project_file_write::resolve_project_mutation_target(
                    &resolve_root,
                    &resolve_path,
                    true,
                )
            })
            .await
            {
                Ok(Ok(path)) => path,
                Ok(Err(ProjectFileWriteError::UnsupportedPlatform)) => {
                    return ToolOutcome::Error {
                        code: "unsupported_platform".into(),
                        message: "project file writes are unavailable on this platform".into(),
                    };
                }
                Ok(Err(_)) => {
                    return ToolOutcome::Error {
                        code: "invalid_path".into(),
                        message: "file path could not be resolved".into(),
                    };
                }
                Err(_) => {
                    return ToolOutcome::Error {
                        code: "path_resolution_failed".into(),
                        message: "file path resolution worker failed before writing".into(),
                    };
                }
            };
            if let Some(message) = self.file_claim_refusal(&path.identity, run.owner).await {
                return ToolOutcome::Error {
                    code: "file_claimed".into(),
                    message,
                };
            }
            let identity = path.identity.clone();
            let bytes = file_contents.into_bytes();
            crate::project_edit::invalidate_read(self, project, run.owner, run.run, &raw_path);
            match self
                .write_project_file(
                    path,
                    expected_hash,
                    Some(std::io::Cursor::new(bytes)),
                    None,
                    cancellation,
                )
                .await
            {
                Ok(Some(result)) => {
                    self.record_file_saved(&identity, run.owner, Some(result.new_hash.clone()));
                    ToolOutcome::Success {
                        content: vec![hull_core::ContentBlock::Text {
                            text: format!("installed {} {}", result.path, result.new_hash),
                        }],
                    }
                }
                Ok(None) => ToolOutcome::Error {
                    code: "write_conflict".into(),
                    message: "project file changed before the write could be installed".into(),
                },
                Err(project_mutation::ProjectMutationWriteError::Cancelled) => {
                    ToolOutcome::Cancelled
                }
                Err(project_mutation::ProjectMutationWriteError::Claimed(holder)) => {
                    let message = format!(
                        "{} is editing this file",
                        self.seat_display_name(holder).await
                    );
                    ToolOutcome::Error {
                        code: "file_claimed".into(),
                        message,
                    }
                }
                Err(project_mutation::ProjectMutationWriteError::InvalidPath) => {
                    ToolOutcome::Error {
                        code: "invalid_path".into(),
                        message: "project-relative path or root is invalid".into(),
                    }
                }
                Err(project_mutation::ProjectMutationWriteError::UnsupportedPlatform) => {
                    ToolOutcome::Error {
                        code: "unsupported_platform".into(),
                        message: "project file writes are unavailable on this platform".into(),
                    }
                }
                Err(project_mutation::ProjectMutationWriteError::OutcomeUnknown) => {
                    ToolOutcome::Error {
                        code: "outcome_unknown".into(),
                        message:
                            "the write may have been installed; inspect the file before retrying"
                                .into(),
                    }
                }
            }
        }
    }
}

#[cfg(all(test, unix))]
mod tests;
