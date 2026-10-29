//! Descriptor-relative traversal rejects symlink replacements at every path component.
use super::{RuntimeError, project_read_cause};
use hull_core::ProjectRelativePath;
use std::{fs::File, path::Path};

#[cfg(unix)]
pub(super) fn open(root: &Path, relative: &ProjectRelativePath) -> Result<File, RuntimeError> {
    use std::{
        ffi::CString,
        fs::OpenOptions,
        os::{
            fd::{AsRawFd, FromRawFd},
            unix::fs::OpenOptionsExt,
        },
    };
    let canonical_root = std::fs::canonicalize(root).map_err(project_read_cause)?;
    let mut directory = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(canonical_root)
        .map_err(project_read_cause)?;
    let mut components = relative.as_str().split('/').peekable();
    while let Some(component) = components.next() {
        let name = CString::new(component).map_err(project_read_cause)?;
        let last = components.peek().is_none();
        let flags = libc::O_RDONLY
            | libc::O_NOFOLLOW
            | libc::O_CLOEXEC
            | if last {
                libc::O_NONBLOCK
            } else {
                libc::O_DIRECTORY
            };
        // SAFETY: name is NUL-terminated and directory owns a live descriptor.
        let descriptor = unsafe { libc::openat(directory.as_raw_fd(), name.as_ptr(), flags) };
        if descriptor < 0 {
            return Err(project_read_cause(std::io::Error::last_os_error()));
        }
        // SAFETY: successful openat returns a fresh descriptor transferred to File exactly once.
        let file = unsafe { File::from_raw_fd(descriptor) };
        if last {
            if !file.metadata().map_err(project_read_cause)?.is_file() {
                return Err(RuntimeError::ArtifactWrite);
            }
            return Ok(file);
        }
        directory = file;
    }
    Err(RuntimeError::ArtifactWrite)
}

#[cfg(not(unix))]
pub(super) fn open(_root: &Path, _relative: &ProjectRelativePath) -> Result<File, RuntimeError> {
    // Fail closed rather than claim descriptor-relative containment on unsupported platforms.
    Err(RuntimeError::ArtifactWrite)
}
