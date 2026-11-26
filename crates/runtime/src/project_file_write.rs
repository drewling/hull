//! Path-based target resolution with directory-anchored mutations for project files.
use crate::{Runtime, project_mutation};
use hull_core::{ContentHash, ProjectId, SeatId, ToolCall, ToolOutcome};
use sha2::{Digest, Sha256};
use std::{
    ffi::CString,
    fs::{self, File, OpenOptions},
    io::{self, Read, Seek, SeekFrom, Write},
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::{
            ffi::OsStrExt,
            fs::{MetadataExt, OpenOptionsExt},
        },
    },
    path::{Path, PathBuf},
};
use tokio_util::sync::CancellationToken;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ProjectFileWriteError {
    InvalidPath,
    Conflict,
    Io,
}

#[derive(Clone, Debug, Eq, PartialEq)]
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
}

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

pub(crate) fn atomic_replace_project_file<R: Read>(
    target: &ProjectMutationTarget,
    expected: Option<&ContentHash>,
    after: Option<R>,
) -> Result<Option<ContentHash>, ProjectFileWriteError> {
    let (parent, leaf) = open_target_parent(target)?;
    replace_in_directory(&parent, &leaf, expected, after)
}

pub(crate) fn atomic_replace_in_project<R: Read>(
    root: &crate::project_root::BoundProjectRoot,
    target: &ProjectMutationTarget,
    expected: Option<&ContentHash>,
    after: Option<R>,
) -> Result<Option<ContentHash>, ProjectFileWriteError> {
    let relative = target
        .absolute_path
        .strip_prefix(root.path())
        .map_err(|_| ProjectFileWriteError::InvalidPath)?;
    let relative = relative
        .to_str()
        .ok_or(ProjectFileWriteError::InvalidPath)?;
    let relative = hull_core::ProjectRelativePath::new(relative)
        .map_err(|_| ProjectFileWriteError::InvalidPath)?;
    let (parent, leaf) = root
        .open_parent(&relative, false)
        .map_err(|_| ProjectFileWriteError::Conflict)?;
    let metadata = parent.metadata().map_err(|_| ProjectFileWriteError::Io)?;
    if metadata.dev() != target.identity.parent_device
        || metadata.ino() != target.identity.parent_inode
        || hex(leaf.as_bytes()) != target.identity.leaf_name_hex
    {
        return Err(ProjectFileWriteError::Conflict);
    }
    replace_in_directory(&parent, &leaf, expected, after)
}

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

pub(crate) fn replace_in_directory<R: Read>(
    parent: &File,
    leaf: &CString,
    expected: Option<&ContentHash>,
    after: Option<R>,
) -> Result<Option<ContentHash>, ProjectFileWriteError> {
    let current = current_hash(parent, leaf)?;
    if current.as_ref().map(|(hash, _)| hash) != expected {
        return Err(ProjectFileWriteError::Conflict);
    }
    let Some(after) = after else {
        if let Some(expected) = expected {
            delete_file_at(parent, leaf, expected)?;
        }
        return Ok(None);
    };
    let permissions = current.map(|(_, permissions)| permissions);
    write_replacement(parent, leaf, expected, permissions, after)
}

fn delete_file_at(
    parent: &File,
    leaf: &CString,
    expected: &ContentHash,
) -> Result<(), ProjectFileWriteError> {
    if current_hash(parent, leaf)?.as_ref().map(|(hash, _)| hash) != Some(expected) {
        return Err(ProjectFileWriteError::Conflict);
    }
    // SAFETY: parent is an open directory and leaf is NUL-terminated.
    if unsafe { libc::unlinkat(parent.as_raw_fd(), leaf.as_ptr(), 0) } != 0 {
        return Err(ProjectFileWriteError::Io);
    }
    Ok(())
}

fn write_replacement<R: Read>(
    parent: &File,
    leaf: &CString,
    expected: Option<&ContentHash>,
    permissions: Option<fs::Permissions>,
    mut after: R,
) -> Result<Option<ContentHash>, ProjectFileWriteError> {
    let (temporary_name, mut temporary) = create_temporary_file(parent)?;
    let result = (|| {
        io::copy(&mut after, &mut temporary).map_err(|_| ProjectFileWriteError::Io)?;
        temporary.flush().map_err(|_| ProjectFileWriteError::Io)?;
        if let Some(permissions) = permissions {
            temporary
                .set_permissions(permissions)
                .map_err(|_| ProjectFileWriteError::Io)?;
        }
        let (after_hash, _) = hash_open_file(&mut temporary)?;
        if current_hash(parent, leaf)?.as_ref().map(|(hash, _)| hash) != expected {
            return Err(ProjectFileWriteError::Conflict);
        }
        install_temporary_file(parent, &temporary_name, &temporary, leaf, expected)?;
        Ok(Some(after_hash))
    })();
    if result.is_err() {
        remove_temporary_file(parent, &temporary_name, &temporary);
    }
    result
}

fn create_temporary_file(parent: &File) -> Result<(CString, File), ProjectFileWriteError> {
    let name = CString::new(format!(".hull-{}.tmp", SeatId::new()))
        .map_err(|_| ProjectFileWriteError::Io)?;
    // SAFETY: parent is an open directory and name is NUL-terminated. O_EXCL avoids collisions.
    let descriptor = unsafe {
        libc::openat(
            parent.as_raw_fd(),
            name.as_ptr(),
            libc::O_RDWR | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            0o666,
        )
    };
    if descriptor < 0 {
        return Err(ProjectFileWriteError::Io);
    }
    // SAFETY: openat returned a fresh descriptor and File assumes its ownership.
    let file = unsafe { File::from_raw_fd(descriptor) };
    Ok((name, file))
}

fn install_temporary_file(
    parent: &File,
    temporary: &CString,
    temporary_file: &File,
    leaf: &CString,
    expected: Option<&ContentHash>,
) -> Result<(), ProjectFileWriteError> {
    // macOS rename/link/unlink are name-based; checks catch prior swaps, not same-user races.
    verify_named_file_matches(parent, temporary, temporary_file)?;
    let result = if expected.is_some() {
        // SAFETY: both names are NUL-terminated and relative to the same open directory.
        unsafe {
            libc::renameat(
                parent.as_raw_fd(),
                temporary.as_ptr(),
                parent.as_raw_fd(),
                leaf.as_ptr(),
            )
        }
    } else {
        // SAFETY: both names are NUL-terminated and relative to the same open directory.
        unsafe {
            libc::linkat(
                parent.as_raw_fd(),
                temporary.as_ptr(),
                parent.as_raw_fd(),
                leaf.as_ptr(),
                0,
            )
        }
    };
    if result != 0 {
        let error = io::Error::last_os_error();
        return if expected.is_none() && error.kind() == io::ErrorKind::AlreadyExists {
            Err(ProjectFileWriteError::Conflict)
        } else {
            Err(ProjectFileWriteError::Io)
        };
    }
    if expected.is_none() {
        remove_temporary_file(parent, temporary, temporary_file);
    }
    Ok(())
}

fn remove_temporary_file(parent: &File, temporary: &CString, temporary_file: &File) {
    if verify_named_file_matches(parent, temporary, temporary_file).is_err() {
        tracing::warn!("temporary project write entry changed; leaving it untouched");
        return;
    }
    // SAFETY: parent is an open directory and temporary is NUL-terminated.
    if unsafe { libc::unlinkat(parent.as_raw_fd(), temporary.as_ptr(), 0) } != 0 {
        tracing::warn!("could not remove temporary project write");
    }
}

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

fn open_named_file(parent: &File, name: &CString) -> Result<Option<File>, ProjectFileWriteError> {
    // SAFETY: parent is an open directory and name is NUL-terminated.
    let descriptor = unsafe {
        libc::openat(
            parent.as_raw_fd(),
            name.as_ptr(),
            libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC,
        )
    };
    if descriptor < 0 {
        let error = io::Error::last_os_error();
        return if error.kind() == io::ErrorKind::NotFound {
            Ok(None)
        } else if error.raw_os_error() == Some(libc::ELOOP) {
            Err(ProjectFileWriteError::Conflict)
        } else {
            Err(ProjectFileWriteError::Io)
        };
    }
    // SAFETY: openat returned a fresh descriptor and File assumes its ownership.
    Ok(Some(unsafe { File::from_raw_fd(descriptor) }))
}

fn verify_named_file_matches(
    parent: &File,
    name: &CString,
    expected_file: &File,
) -> Result<(), ProjectFileWriteError> {
    // SAFETY: libc::stat is a plain C struct with no invalid bit patterns.
    let mut named_metadata: libc::stat = unsafe { std::mem::zeroed() };
    // SAFETY: parent is an open directory and name is NUL-terminated; fstatat fills the struct.
    let result = unsafe {
        libc::fstatat(
            parent.as_raw_fd(),
            name.as_ptr(),
            &mut named_metadata,
            libc::AT_SYMLINK_NOFOLLOW,
        )
    };
    if result != 0 {
        let error = io::Error::last_os_error();
        return if error.kind() == io::ErrorKind::NotFound {
            Err(ProjectFileWriteError::Conflict)
        } else {
            Err(ProjectFileWriteError::Io)
        };
    }
    let expected_metadata = expected_file
        .metadata()
        .map_err(|_| ProjectFileWriteError::Io)?;
    if named_metadata.st_dev as u64 != expected_metadata.dev()
        || named_metadata.st_ino as u64 != expected_metadata.ino()
    {
        return Err(ProjectFileWriteError::Conflict);
    }
    Ok(())
}

fn hash_open_file(
    file: &mut File,
) -> Result<(ContentHash, fs::Permissions), ProjectFileWriteError> {
    let metadata = file.metadata().map_err(|_| ProjectFileWriteError::Io)?;
    if !metadata.is_file() {
        return Err(ProjectFileWriteError::InvalidPath);
    }
    file.seek(SeekFrom::Start(0))
        .map_err(|_| ProjectFileWriteError::Io)?;
    let mut digest = Sha256::new();
    let mut buffer = [0; 16 * 1024];
    loop {
        let count = file
            .read(&mut buffer)
            .map_err(|_| ProjectFileWriteError::Io)?;
        if count == 0 {
            break;
        }
        digest.update(buffer.get(..count).ok_or(ProjectFileWriteError::Io)?);
    }
    let value: String = digest
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let hash = ContentHash::new(value).map_err(|_| ProjectFileWriteError::Io)?;
    Ok((hash, metadata.permissions()))
}

fn current_hash(
    parent: &File,
    name: &CString,
) -> Result<Option<(ContentHash, fs::Permissions)>, ProjectFileWriteError> {
    let Some(mut file) = open_named_file(parent, name)? else {
        return Ok(None);
    };
    hash_open_file(&mut file).map(Some)
}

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
        let limited_root = match self.project_file_tool_limit_enabled().await {
            Ok(false) => None,
            Ok(true) => match self.bound_project_root(project).await {
                Ok(root) => Some(root),
                Err(_) => {
                    return crate::tools::tool_error(
                        "invalid_path",
                        "The project folder is unavailable.",
                    );
                }
            },
            Err(_) => {
                return crate::tools::tool_error(
                    "file_limit_unavailable",
                    "Could not check the file-tool limit. Retry.",
                );
            }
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
        let resolve_root = root.clone();
        let resolve_path = raw_path.clone();
        let resolve_cancellation = cancellation.clone();
        let mutation_root = limited_root.clone();
        let path = match tokio::task::spawn_blocking(move || {
            if let Some(bound) = limited_root {
                if resolve_cancellation.is_cancelled() {
                    return Err(ProjectFileWriteError::InvalidPath);
                }
                bound
                    .verify_current()
                    .map_err(|_| ProjectFileWriteError::InvalidPath)?;
                let target = crate::project_root::file_tool_resolved_path(
                    bound.path(),
                    Path::new(&resolve_path),
                )
                .ok_or(ProjectFileWriteError::InvalidPath)?;
                let relative = target
                    .strip_prefix(bound.path())
                    .map_err(|_| ProjectFileWriteError::InvalidPath)?;
                let relative = relative
                    .to_str()
                    .ok_or(ProjectFileWriteError::InvalidPath)?;
                let relative = hull_core::ProjectRelativePath::new(relative)
                    .map_err(|_| ProjectFileWriteError::InvalidPath)?;
                let (_parent, _name) = bound
                    .open_parent(&relative, true)
                    .map_err(|_| ProjectFileWriteError::InvalidPath)?;
                let target = resolve_project_mutation_target(
                    bound.path(),
                    target.to_str().ok_or(ProjectFileWriteError::InvalidPath)?,
                    false,
                )?;
                if !target.absolute_path.starts_with(bound.path()) {
                    return Err(ProjectFileWriteError::InvalidPath);
                }
                Ok(target)
            } else {
                resolve_project_mutation_target(&resolve_root, &resolve_path, true)
            }
        })
        .await
        {
            Ok(Ok(path)) => path,
            Ok(Err(_)) if cancellation.is_cancelled() => return ToolOutcome::Cancelled,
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
        let bytes = file_contents.into_bytes();
        crate::project_edit::invalidate_read(self, project, run.owner, run.run, &raw_path);
        match self
            .write_project_file(
                path,
                expected_hash,
                Some(std::io::Cursor::new(bytes)),
                cancellation,
                mutation_root,
            )
            .await
        {
            Ok(Some(result)) => ToolOutcome::Success {
                content: vec![hull_core::ContentBlock::Text {
                    text: format!("installed {} {}", result.path, result.new_hash),
                }],
            },
            Ok(None) => ToolOutcome::Error {
                code: "write_conflict".into(),
                message: "project file changed before the write could be installed".into(),
            },
            Err(project_mutation::ProjectMutationWriteError::Cancelled) => ToolOutcome::Cancelled,
            Err(project_mutation::ProjectMutationWriteError::InvalidPath) => ToolOutcome::Error {
                code: "invalid_path".into(),
                message: "project-relative path or root is invalid".into(),
            },
            Err(project_mutation::ProjectMutationWriteError::OutcomeUnknown) => {
                ToolOutcome::Error {
                    code: "outcome_unknown".into(),
                    message: "the write may have been installed; inspect the file before retrying"
                        .into(),
                }
            }
        }
    }
}

#[cfg(test)]
mod tests;
