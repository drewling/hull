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

fn replace_in_directory<R: Read>(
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
mod tests {
    use super::*;
    use std::{
        fs,
        os::unix::fs::{PermissionsExt, symlink},
    };

    struct ParentSwapReader {
        parent: PathBuf,
        moved: PathBuf,
        outside: PathBuf,
        content: &'static [u8],
        swapped: bool,
    }

    struct TemporaryEntrySwapReader {
        parent: PathBuf,
        substitute: PathBuf,
        content: &'static [u8],
        swapped: bool,
    }

    impl Read for TemporaryEntrySwapReader {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            if !self.swapped {
                let temporary = fs::read_dir(&self.parent)?
                    .filter_map(Result::ok)
                    .map(|entry| entry.path())
                    .find(|path| {
                        path.file_name().is_some_and(|name| {
                            let name = name.to_string_lossy();
                            name.starts_with(".hull-") && name.ends_with(".tmp")
                        })
                    })
                    .ok_or_else(|| io::Error::other("temporary project file missing"))?;
                fs::rename(&self.substitute, temporary)?;
                self.swapped = true;
            }
            let count = self.content.len().min(buffer.len());
            if count == 0 {
                return Ok(0);
            }
            let source = self
                .content
                .get(..count)
                .ok_or_else(|| io::Error::other("invalid source range"))?;
            let destination = buffer
                .get_mut(..count)
                .ok_or_else(|| io::Error::other("invalid destination range"))?;
            destination.copy_from_slice(source);
            self.content = self
                .content
                .get(count..)
                .ok_or_else(|| io::Error::other("invalid remaining range"))?;
            Ok(count)
        }
    }

    impl Read for ParentSwapReader {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            if !self.swapped {
                fs::rename(&self.parent, &self.moved)?;
                symlink(&self.outside, &self.parent)?;
                self.swapped = true;
            }
            let count = self.content.len().min(buffer.len());
            if count == 0 {
                return Ok(0);
            }
            let source = self
                .content
                .get(..count)
                .ok_or_else(|| io::Error::other("invalid source range"))?;
            let destination = buffer
                .get_mut(..count)
                .ok_or_else(|| io::Error::other("invalid destination range"))?;
            destination.copy_from_slice(source);
            self.content = self
                .content
                .get(count..)
                .ok_or_else(|| io::Error::other("invalid remaining range"))?;
            Ok(count)
        }
    }

    #[test]
    fn failed_write_leaves_original_and_removes_temporary_file() {
        struct FailedRead;
        impl Read for FailedRead {
            fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
                Err(io::Error::other("injected read failure"))
            }
        }
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("file");
        fs::write(&path, "before").unwrap();
        let target = resolve_project_mutation_target(root.path(), "file", false).unwrap();
        assert_eq!(
            atomic_replace_project_file(
                &target,
                Some(&ContentHash::sha256(b"before")),
                Some(FailedRead)
            ),
            Err(ProjectFileWriteError::Io)
        );
        assert_eq!(fs::read(&path).unwrap(), b"before");
        assert_eq!(fs::read_dir(root.path()).unwrap().count(), 1);
    }

    #[test]
    fn replacement_preserves_mode_and_follows_symlink_targets() {
        let root = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let ordinary = root.path().join("ordinary");
        fs::write(&ordinary, "ordinary").unwrap();
        let ordinary_mode = fs::metadata(&ordinary).unwrap().permissions().mode() & 0o777;
        let new_target = resolve_project_mutation_target(root.path(), "new", false).unwrap();
        atomic_replace_project_file(&new_target, None, Some(&b"new"[..])).unwrap();
        assert_eq!(
            fs::metadata(root.path().join("new"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            ordinary_mode
        );

        let path = outside.path().join("script");
        fs::write(&path, "before").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o4751)).unwrap();
        symlink(&path, root.path().join("linked")).unwrap();
        let target = resolve_project_mutation_target(root.path(), "linked", false).unwrap();
        atomic_replace_project_file(
            &target,
            Some(&ContentHash::sha256(b"before")),
            Some(&b"after"[..]),
        )
        .unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"after");
        assert!(root.path().join("linked").is_symlink());
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o7777,
            0o4751
        );
    }

    #[test]
    fn target_identity_resolves_aliases_but_distinguishes_hard_links() {
        let root = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let file = outside.path().join("file");
        fs::write(&file, "content").unwrap();
        symlink(&outside, root.path().join("linked-dir")).unwrap();
        fs::hard_link(&file, outside.path().join("hard-link")).unwrap();
        let direct =
            resolve_project_mutation_target(root.path(), file.to_str().unwrap(), false).unwrap();
        let symlinked =
            resolve_project_mutation_target(root.path(), "linked-dir/file", false).unwrap();
        let hard_link = resolve_project_mutation_target(
            root.path(),
            outside.path().join("hard-link").to_str().unwrap(),
            false,
        )
        .unwrap();
        assert_eq!(direct.identity, symlinked.identity);
        assert_ne!(direct.identity, hard_link.identity);
    }

    #[test]
    fn delete_requires_the_observed_hash() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("file");
        fs::write(&path, "changed").unwrap();
        let target = resolve_project_mutation_target(root.path(), "file", false).unwrap();
        assert_eq!(
            atomic_replace_project_file(
                &target,
                Some(&ContentHash::sha256(b"before")),
                None::<&[u8]>,
            ),
            Err(ProjectFileWriteError::Conflict)
        );
        assert_eq!(fs::read(&path).unwrap(), b"changed");
    }

    #[test]
    fn replacement_rejects_a_replaced_temporary_entry() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("file");
        let substitute = root.path().join("substitute");
        fs::write(&path, b"before").unwrap();
        fs::write(&substitute, b"substituted").unwrap();
        fs::set_permissions(&substitute, fs::Permissions::from_mode(0o4751)).unwrap();
        let target = resolve_project_mutation_target(root.path(), "file", false).unwrap();
        let reader = TemporaryEntrySwapReader {
            parent: root.path().to_path_buf(),
            substitute,
            content: b"intended",
            swapped: false,
        };

        let result = atomic_replace_project_file(
            &target,
            Some(&ContentHash::sha256(b"before")),
            Some(reader),
        );

        assert_eq!(result, Err(ProjectFileWriteError::Conflict));
        assert_eq!(fs::read(path).unwrap(), b"before");
        let remaining_temporary_entries: Vec<_> = fs::read_dir(root.path())
            .unwrap()
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|path| {
                path.file_name().is_some_and(|name| {
                    let name = name.to_string_lossy();
                    name.starts_with(".hull-") && name.ends_with(".tmp")
                })
            })
            .collect();
        assert_eq!(remaining_temporary_entries.len(), 1);
        assert_eq!(
            fs::read(&remaining_temporary_entries[0]).unwrap(),
            b"substituted"
        );
        assert_eq!(
            fs::metadata(&remaining_temporary_entries[0])
                .unwrap()
                .permissions()
                .mode()
                & 0o7777,
            0o4751
        );
    }

    #[test]
    fn opened_parent_anchors_writes_after_a_symlink_swap() {
        let root = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let parent = root.path().join("parent");
        let moved = root.path().join("moved");
        fs::create_dir(&parent).unwrap();
        fs::write(parent.join("file"), b"before").unwrap();
        fs::write(outside.path().join("file"), b"outside").unwrap();
        let target = resolve_project_mutation_target(root.path(), "parent/file", false).unwrap();
        let reader = ParentSwapReader {
            parent: parent.clone(),
            moved: moved.clone(),
            outside: outside.path().to_path_buf(),
            content: b"after",
            swapped: false,
        };

        let result = atomic_replace_project_file(
            &target,
            Some(&ContentHash::sha256(b"before")),
            Some(reader),
        );

        assert_eq!(result, Ok(Some(ContentHash::sha256(b"after"))));
        assert_eq!(fs::read(moved.join("file")).unwrap(), b"after");
        assert_eq!(fs::read(outside.path().join("file")).unwrap(), b"outside");
        assert!(parent.is_symlink());
    }

    #[test]
    fn opened_parent_anchors_deletes_after_a_symlink_swap() {
        let root = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let parent_path = root.path().join("parent");
        let moved = root.path().join("moved");
        fs::create_dir(&parent_path).unwrap();
        fs::write(parent_path.join("file"), b"before").unwrap();
        fs::write(outside.path().join("file"), b"outside").unwrap();
        let target = resolve_project_mutation_target(root.path(), "parent/file", false).unwrap();
        let (parent, leaf) = open_target_parent(&target).unwrap();
        fs::rename(&parent_path, &moved).unwrap();
        symlink(outside.path(), &parent_path).unwrap();

        delete_file_at(&parent, &leaf, &ContentHash::sha256(b"before")).unwrap();

        assert!(!moved.join("file").exists());
        assert_eq!(fs::read(outside.path().join("file")).unwrap(), b"outside");
    }
}
