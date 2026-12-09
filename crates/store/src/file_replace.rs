//! Hash-guarded file replacement anchored to an already opened parent directory.
use hull_core::ContentHash;
#[cfg(unix)]
use hull_core::SeatId;
#[cfg(unix)]
use sha2::{Digest, Sha256};
use std::{ffi::CString, fs::File, io::Read};
#[cfg(unix)]
use std::{
    fs,
    io::{self, Seek, SeekFrom, Write},
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::fs::MetadataExt,
    },
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProjectFileWriteError {
    InvalidPath,
    Conflict,
    Io,
    UnsupportedPlatform,
}

/// Replaces or deletes `leaf` in `parent` only if its content hash still equals `expected`
/// (`None` means the file must not exist). A successful replacement keeps the file's permissions.
#[cfg(unix)]
pub fn replace_in_directory<R: Read>(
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

#[cfg(unix)]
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

#[cfg(unix)]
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

#[cfg(unix)]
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

#[cfg(unix)]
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

#[cfg(unix)]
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

#[cfg(unix)]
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

#[cfg(unix)]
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

#[cfg(unix)]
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

#[cfg(unix)]
fn current_hash(
    parent: &File,
    name: &CString,
) -> Result<Option<(ContentHash, fs::Permissions)>, ProjectFileWriteError> {
    let Some(mut file) = open_named_file(parent, name)? else {
        return Ok(None);
    };
    hash_open_file(&mut file).map(Some)
}

#[cfg(not(unix))]
pub fn replace_in_directory<R: Read>(
    _parent: &File,
    _leaf: &CString,
    _expected: Option<&ContentHash>,
    _after: Option<R>,
) -> Result<Option<ContentHash>, ProjectFileWriteError> {
    // No path-based fallback is safe here. Fail before reading or changing any file.
    Err(ProjectFileWriteError::UnsupportedPlatform)
}
