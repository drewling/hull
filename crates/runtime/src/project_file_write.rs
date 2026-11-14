//! Path-based atomic writes for user-selected project-file targets.
use hull_core::ContentHash;
use sha2::{Digest, Sha256};
use std::{
    fs::{self, OpenOptions},
    io::{self, Read, Write},
    os::unix::{
        ffi::OsStrExt,
        fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
    },
    path::{Path, PathBuf},
};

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
    verify_target_identity(target)?;
    let path = &target.absolute_path;
    let current = current_hash(path)?;
    if current.as_ref().map(|(hash, _)| hash) != expected {
        return Err(ProjectFileWriteError::Conflict);
    }
    let Some(mut after) = after else {
        if current.is_none() {
            return Ok(None);
        }
        verify_target_identity(target)?;
        fs::remove_file(path).map_err(|_| ProjectFileWriteError::Io)?;
        return Ok(None);
    };

    let parent = path.parent().ok_or(ProjectFileWriteError::InvalidPath)?;
    let mut builder = tempfile::Builder::new();
    builder.permissions(fs::Permissions::from_mode(0o666));
    let mut temporary = builder
        .tempfile_in(parent)
        .map_err(|_| ProjectFileWriteError::Io)?;
    io::copy(&mut after, &mut temporary).map_err(|_| ProjectFileWriteError::Io)?;
    temporary.flush().map_err(|_| ProjectFileWriteError::Io)?;
    if let Some((_, permissions)) = &current {
        temporary
            .as_file()
            .set_permissions(permissions.clone())
            .map_err(|_| ProjectFileWriteError::Io)?;
    }
    let after_hash = current_hash(temporary.path())?
        .map(|(hash, _)| hash)
        .ok_or(ProjectFileWriteError::Io)?;
    verify_target_identity(target)?;
    let current = current_hash(path)?;
    if current.as_ref().map(|(hash, _)| hash) != expected {
        return Err(ProjectFileWriteError::Conflict);
    }
    if expected.is_some() {
        temporary
            .persist(path)
            .map_err(|_| ProjectFileWriteError::Io)?;
    } else {
        temporary.persist_noclobber(path).map_err(|error| {
            if error.error.kind() == io::ErrorKind::AlreadyExists {
                ProjectFileWriteError::Conflict
            } else {
                ProjectFileWriteError::Io
            }
        })?;
    }
    Ok(Some(after_hash))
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

fn current_hash(
    path: &Path,
) -> Result<Option<(ContentHash, fs::Permissions)>, ProjectFileWriteError> {
    let mut options = OpenOptions::new();
    options
        .read(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW);
    let mut file = match options.open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) if error.raw_os_error() == Some(libc::ELOOP) => {
            return Err(ProjectFileWriteError::Conflict);
        }
        Err(_) => return Err(ProjectFileWriteError::Io),
    };
    let metadata = file.metadata().map_err(|_| ProjectFileWriteError::Io)?;
    if !metadata.is_file() {
        return Err(ProjectFileWriteError::InvalidPath);
    }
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
    ContentHash::new(value)
        .map(|hash| Some((hash, metadata.permissions())))
        .map_err(|_| ProjectFileWriteError::Io)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs,
        os::unix::fs::{PermissionsExt, symlink},
    };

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
        fs::set_permissions(&path, fs::Permissions::from_mode(0o751)).unwrap();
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
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o751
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
}
