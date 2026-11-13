//! Project writes remain inside the opened directory even if a path component is replaced.
use hull_core::{ContentHash, ProjectRelativePath, SeatId};
use hull_store::ProjectFileWriteError;
use sha2::{Digest, Sha256};
use std::{
    ffi::CString,
    fs::{File, OpenOptions},
    io::{self, Read, Write},
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::fs::{OpenOptionsExt, PermissionsExt},
    },
    path::Path,
};

pub(crate) fn atomic_replace_project_file<R: Read>(
    root: &Path,
    path: &ProjectRelativePath,
    expected: Option<&ContentHash>,
    after: Option<R>,
) -> Result<Option<ContentHash>, ProjectFileWriteError> {
    hull_store::validate_project_root(root).map_err(|_| ProjectFileWriteError::InvalidPath)?;
    let mut parent = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(root)
        .map_err(|_| ProjectFileWriteError::InvalidPath)?;
    let mut components = path.as_str().split('/').peekable();
    while let Some(component) = components.next() {
        let name = CString::new(component).map_err(|_| ProjectFileWriteError::InvalidPath)?;
        if components.peek().is_none() {
            return replace_in_directory(&parent, &name, expected, after);
        }
        parent = open_directory(&parent, &name, after.is_some())?;
    }
    Err(ProjectFileWriteError::InvalidPath)
}

fn open_directory(
    parent: &File,
    name: &CString,
    create: bool,
) -> Result<File, ProjectFileWriteError> {
    let flags = libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC;
    // SAFETY: parent is an open directory and name is NUL-terminated.
    let mut fd = unsafe { libc::openat(parent.as_raw_fd(), name.as_ptr(), flags) };
    if fd < 0 && create && io::Error::last_os_error().kind() == io::ErrorKind::NotFound {
        // SAFETY: parent is an open directory and name is NUL-terminated.
        let result = unsafe { libc::mkdirat(parent.as_raw_fd(), name.as_ptr(), 0o777) };
        if result < 0 && io::Error::last_os_error().kind() != io::ErrorKind::AlreadyExists {
            return Err(ProjectFileWriteError::Io);
        }
        // SAFETY: parent is an open directory and name is NUL-terminated.
        fd = unsafe { libc::openat(parent.as_raw_fd(), name.as_ptr(), flags) };
    }
    if fd < 0 {
        return Err(ProjectFileWriteError::InvalidPath);
    }
    // SAFETY: openat returned a fresh descriptor and File assumes its ownership.
    Ok(unsafe { File::from_raw_fd(fd) })
}

fn current_hash(
    parent: &File,
    name: &CString,
) -> Result<Option<(ContentHash, u32)>, ProjectFileWriteError> {
    // SAFETY: parent is an open directory and name is NUL-terminated.
    let fd = unsafe {
        libc::openat(
            parent.as_raw_fd(),
            name.as_ptr(),
            libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC,
        )
    };
    if fd < 0 {
        return if io::Error::last_os_error().kind() == io::ErrorKind::NotFound {
            Ok(None)
        } else {
            Err(ProjectFileWriteError::InvalidPath)
        };
    }
    // SAFETY: openat returned a fresh descriptor and File assumes its ownership.
    let mut file = unsafe { File::from_raw_fd(fd) };
    let metadata = file.metadata().map_err(|_| ProjectFileWriteError::Io)?;
    if !metadata.is_file() {
        return Err(ProjectFileWriteError::InvalidPath);
    }
    let mut digest = Sha256::new();
    let mut buffer = [0; 16384];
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
        .map(|hash| Some((hash, metadata.permissions().mode())))
        .map_err(|_| ProjectFileWriteError::Io)
}

fn replace_in_directory<R: Read>(
    parent: &File,
    name: &CString,
    expected: Option<&ContentHash>,
    after: Option<R>,
) -> Result<Option<ContentHash>, ProjectFileWriteError> {
    let current = current_hash(parent, name)?;
    if current.as_ref().map(|(hash, _)| hash) != expected {
        return Err(ProjectFileWriteError::Conflict);
    }
    let mode = current.map(|(_, mode)| mode);
    let Some(mut after) = after else {
        if expected.is_none() {
            return Ok(None);
        }
        // SAFETY: parent is an open directory and name is NUL-terminated.
        if unsafe { libc::unlinkat(parent.as_raw_fd(), name.as_ptr(), 0) } != 0 {
            return Err(ProjectFileWriteError::Io);
        }
        return Ok(None);
    };
    let temporary = CString::new(format!(".hull-{}.tmp", SeatId::new()))
        .map_err(|_| ProjectFileWriteError::Io)?;
    // SAFETY: parent is an open directory and temporary is NUL-terminated. O_EXCL prevents following an existing entry.
    let fd = unsafe {
        libc::openat(
            parent.as_raw_fd(),
            temporary.as_ptr(),
            libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_CLOEXEC,
            0o666,
        )
    };
    if fd < 0 {
        return Err(ProjectFileWriteError::Io);
    }
    // SAFETY: openat returned a fresh descriptor and File assumes its ownership.
    let mut file = unsafe { File::from_raw_fd(fd) };
    let result = (|| {
        if let Some(mode) = mode {
            file.set_permissions(std::fs::Permissions::from_mode(mode))
                .map_err(|_| ProjectFileWriteError::Io)?;
        }
        io::copy(&mut after, &mut file).map_err(|_| ProjectFileWriteError::Io)?;
        file.flush().map_err(|_| ProjectFileWriteError::Io)?;
        let (hash, _) = current_hash(parent, &temporary)?.ok_or(ProjectFileWriteError::Io)?;
        if current_hash(parent, name)?.as_ref().map(|(hash, _)| hash) != expected {
            return Err(ProjectFileWriteError::Conflict);
        }
        // SAFETY: both paths are NUL-terminated names relative to the same live directory.
        if unsafe {
            libc::renameat(
                parent.as_raw_fd(),
                temporary.as_ptr(),
                parent.as_raw_fd(),
                name.as_ptr(),
            )
        } != 0
        {
            return Err(ProjectFileWriteError::Io);
        }
        Ok(Some(hash))
    })();
    if result.is_err() {
        // SAFETY: temporary names our own file in the live directory. Cleanup is best-effort.
        if unsafe { libc::unlinkat(parent.as_raw_fd(), temporary.as_ptr(), 0) } != 0 {
            tracing::warn!("could not remove temporary project write");
        }
    }
    result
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
        fs::write(root.path().join("file"), "before").unwrap();
        let path = ProjectRelativePath::new("file").unwrap();
        assert_eq!(
            atomic_replace_project_file(
                &fs::canonicalize(root.path()).unwrap(),
                &path,
                Some(&ContentHash::sha256(b"before")),
                Some(FailedRead)
            ),
            Err(ProjectFileWriteError::Io)
        );
        assert_eq!(fs::read(root.path().join("file")).unwrap(), b"before");
        assert_eq!(fs::read_dir(root.path()).unwrap().count(), 1);
    }

    #[test]
    fn replacement_preserves_file_permissions_and_rejects_symlinks() {
        let root = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let file = root.path().join("script");
        fs::write(&file, "before").unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o751)).unwrap();
        let path = ProjectRelativePath::new("script").unwrap();
        atomic_replace_project_file(
            &fs::canonicalize(root.path()).unwrap(),
            &path,
            Some(&ContentHash::sha256(b"before")),
            Some(&b"after"[..]),
        )
        .unwrap();
        assert_eq!(
            fs::metadata(&file).unwrap().permissions().mode() & 0o777,
            0o751
        );
        fs::write(outside.path().join("private"), "secret").unwrap();
        symlink(outside.path(), root.path().join("escape")).unwrap();
        let escape = ProjectRelativePath::new("escape/private").unwrap();
        assert_eq!(
            atomic_replace_project_file(
                &fs::canonicalize(root.path()).unwrap(),
                &escape,
                None,
                Some(&b"changed"[..])
            ),
            Err(ProjectFileWriteError::InvalidPath)
        );
        assert_eq!(fs::read(outside.path().join("private")).unwrap(), b"secret");
    }

    #[test]
    fn opened_parent_prevents_symlink_swap_from_redirecting_write() {
        let root = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        fs::create_dir(root.path().join("parent")).unwrap();
        fs::write(root.path().join("parent/file"), "before").unwrap();
        fs::write(outside.path().join("file"), "outside").unwrap();
        let parent = File::open(root.path().join("parent")).unwrap();
        fs::rename(root.path().join("parent"), root.path().join("moved")).unwrap();
        symlink(outside.path(), root.path().join("parent")).unwrap();
        let name = CString::new("file").unwrap();
        replace_in_directory(
            &parent,
            &name,
            Some(&ContentHash::sha256(b"before")),
            Some(&b"after"[..]),
        )
        .unwrap();
        assert_eq!(fs::read(root.path().join("moved/file")).unwrap(), b"after");
        assert_eq!(fs::read(outside.path().join("file")).unwrap(), b"outside");
    }
}
