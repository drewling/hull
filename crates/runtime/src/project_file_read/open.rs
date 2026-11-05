//! Descriptor-relative traversal rejects symlink replacements at every path component.
use super::{RuntimeError, project_read_cause};
use hull_core::ProjectRelativePath;
use std::{fs::File, path::Path};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ReviewFileOpenFailure {
    MissingTarget,
    CouldNotOpen,
}

struct OpenFailure {
    error: RuntimeError,
    review: ReviewFileOpenFailure,
}

#[cfg(unix)]
pub(crate) fn open(root: &Path, relative: &ProjectRelativePath) -> Result<File, RuntimeError> {
    open_inner(root, relative).map_err(|failure| failure.error)
}

#[cfg(unix)]
pub(crate) fn open_for_review(
    root: &Path,
    relative: &ProjectRelativePath,
) -> Result<File, ReviewFileOpenFailure> {
    open_inner(root, relative).map_err(|failure| failure.review)
}

#[cfg(unix)]
fn open_inner(root: &Path, relative: &ProjectRelativePath) -> Result<File, OpenFailure> {
    use std::{
        ffi::CString,
        fs::OpenOptions,
        os::{
            fd::{AsRawFd, FromRawFd},
            unix::fs::OpenOptionsExt,
        },
    };
    let canonical_root = std::fs::canonicalize(root).map_err(|error| OpenFailure {
        error: project_read_cause(error),
        review: ReviewFileOpenFailure::CouldNotOpen,
    })?;
    let mut directory = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(canonical_root)
        .map_err(|error| OpenFailure {
            error: project_read_cause(error),
            review: ReviewFileOpenFailure::CouldNotOpen,
        })?;
    let mut components = relative.as_str().split('/').peekable();
    while let Some(component) = components.next() {
        let last = components.peek().is_none();
        let name = CString::new(component).map_err(|error| OpenFailure {
            error: project_read_cause(error),
            review: ReviewFileOpenFailure::CouldNotOpen,
        })?;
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
            let error = std::io::Error::last_os_error();
            let review = if last && error.kind() == std::io::ErrorKind::NotFound {
                ReviewFileOpenFailure::MissingTarget
            } else {
                ReviewFileOpenFailure::CouldNotOpen
            };
            return Err(OpenFailure {
                error: project_read_cause(error),
                review,
            });
        }
        // SAFETY: successful openat returns a fresh descriptor transferred to File exactly once.
        let file = unsafe { File::from_raw_fd(descriptor) };
        if last {
            let metadata = file.metadata().map_err(|error| OpenFailure {
                error: project_read_cause(error),
                review: ReviewFileOpenFailure::CouldNotOpen,
            })?;
            if !metadata.is_file() {
                return Err(OpenFailure {
                    error: RuntimeError::ArtifactWrite,
                    review: ReviewFileOpenFailure::CouldNotOpen,
                });
            }
            return Ok(file);
        }
        directory = file;
    }
    Err(OpenFailure {
        error: RuntimeError::ArtifactWrite,
        review: ReviewFileOpenFailure::CouldNotOpen,
    })
}

#[cfg(not(unix))]
pub(crate) fn open(_root: &Path, _relative: &ProjectRelativePath) -> Result<File, RuntimeError> {
    // Fail closed rather than claim descriptor-relative containment on unsupported platforms.
    Err(RuntimeError::ArtifactWrite)
}

#[cfg(not(unix))]
pub(crate) fn open_for_review(
    _root: &Path,
    _relative: &ProjectRelativePath,
) -> Result<File, ReviewFileOpenFailure> {
    Err(ReviewFileOpenFailure::CouldNotOpen)
}

#[cfg(all(test, unix))]
mod tests {
    use super::{ReviewFileOpenFailure, open_for_review};
    use hull_core::ProjectRelativePath;
    use std::{fs, os::unix::fs::symlink};

    #[test]
    fn review_open_distinguishes_missing_target_from_missing_parent() {
        let root = tempfile::tempdir().expect("project root");
        let target = ProjectRelativePath::new("missing.txt").expect("valid target");
        fs::create_dir(root.path().join("present")).expect("create parent directory");
        let nested_missing = ProjectRelativePath::new("present/missing.txt").expect("valid target");
        let missing_parent =
            ProjectRelativePath::new("missing-parent/file.txt").expect("valid target");

        assert_eq!(
            open_for_review(root.path(), &target).unwrap_err(),
            ReviewFileOpenFailure::MissingTarget
        );
        assert_eq!(
            open_for_review(root.path(), &nested_missing).unwrap_err(),
            ReviewFileOpenFailure::MissingTarget
        );
        assert_eq!(
            open_for_review(root.path(), &missing_parent).unwrap_err(),
            ReviewFileOpenFailure::CouldNotOpen
        );
    }

    #[test]
    fn review_open_rejects_symlink_without_reading_target() {
        let root = tempfile::tempdir().expect("project root");
        let outside = tempfile::tempdir().expect("outside directory");
        symlink(outside.path(), root.path().join("escape")).expect("create project symlink");
        let target = ProjectRelativePath::new("escape/file.txt").expect("valid target");

        assert_eq!(
            open_for_review(root.path(), &target).unwrap_err(),
            ReviewFileOpenFailure::CouldNotOpen
        );
    }
}
