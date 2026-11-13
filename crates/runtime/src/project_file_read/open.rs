//! Public reads use direct paths; mutation and review reads stay descriptor-relative.
use super::{RuntimeError, project_read_cause};
use crate::project_root::BoundProjectRoot;
use hull_core::ProjectRelativePath;
#[cfg(unix)]
use std::os::unix::fs::OpenOptionsExt;
use std::{
    fs::{File, OpenOptions},
    path::Path,
};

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
pub fn open(root: &Path, relative: &ProjectRelativePath) -> Result<File, RuntimeError> {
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
    let root = BoundProjectRoot::open(root.to_path_buf()).map_err(|error| OpenFailure {
        error,
        review: ReviewFileOpenFailure::CouldNotOpen,
    })?;
    open_bound_inner(&root, relative)
}

pub(super) fn open_path(path: &Path) -> Result<File, RuntimeError> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    options.custom_flags(libc::O_NONBLOCK); // Avoid blocking on FIFOs before rejecting non-files.
    let file = options.open(path).map_err(project_read_cause)?;
    if !file.metadata().map_err(project_read_cause)?.is_file() {
        return Err(RuntimeError::ArtifactWrite);
    }
    Ok(file)
}

fn open_bound_inner(
    root: &BoundProjectRoot,
    relative: &ProjectRelativePath,
) -> Result<File, OpenFailure> {
    use std::os::fd::{AsRawFd, FromRawFd};
    let (directory, name) = root
        .open_parent(relative, false)
        .map_err(|error| OpenFailure {
            error: project_read_cause(error),
            review: ReviewFileOpenFailure::CouldNotOpen,
        })?;
    let flags = libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK;
    // SAFETY: name is NUL-terminated and directory owns a live descriptor.
    let descriptor = unsafe { libc::openat(directory.as_raw_fd(), name.as_ptr(), flags) };
    if descriptor < 0 {
        let error = std::io::Error::last_os_error();
        let review = if error.kind() == std::io::ErrorKind::NotFound {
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
    Ok(file)
}

#[cfg(all(test, unix))]
mod tests {
    use super::{ReviewFileOpenFailure, open_for_review};
    use hull_core::ProjectRelativePath;
    use std::{fs, os::unix::fs::symlink};

    #[test]
    fn opened_project_root_does_not_follow_a_later_symlink_replacement() {
        use std::io::Read;

        let scratch = tempfile::tempdir().unwrap();
        let root = scratch.path().join("project");
        let outside = scratch.path().join("outside");
        fs::create_dir(&root).unwrap();
        fs::create_dir(&outside).unwrap();
        fs::write(root.join("file.txt"), "original").unwrap();
        fs::write(outside.join("file.txt"), "outside").unwrap();
        let bound = super::BoundProjectRoot::open(fs::canonicalize(&root).unwrap()).unwrap();
        fs::rename(&root, scratch.path().join("moved")).unwrap();
        symlink(&outside, &root).unwrap();
        let path = ProjectRelativePath::new("file.txt").unwrap();
        let mut file = super::open_bound_inner(&bound, &path)
            .map_err(|failure| failure.error)
            .unwrap();
        let mut text = String::new();
        file.read_to_string(&mut text).unwrap();
        assert_eq!(text, "original");
        assert_eq!(
            fs::read_to_string(outside.join("file.txt")).unwrap(),
            "outside"
        );
        let nested = ProjectRelativePath::new("new/child/file.txt").unwrap();
        bound.open_parent(&nested, true).unwrap();
        assert!(scratch.path().join("moved/new/child").is_dir());
        assert!(!outside.join("new").exists());
    }

    #[test]
    fn review_open_distinguishes_missing_target_from_missing_parent() {
        let directory = tempfile::tempdir().expect("project root");
        let root = std::fs::canonicalize(directory.path()).expect("canonical root");
        let target = ProjectRelativePath::new("missing.txt").expect("valid target");
        fs::create_dir(root.join("present")).expect("create parent directory");
        let nested_missing = ProjectRelativePath::new("present/missing.txt").expect("valid target");
        let missing_parent =
            ProjectRelativePath::new("missing-parent/file.txt").expect("valid target");

        assert_eq!(
            open_for_review(&root, &target).unwrap_err(),
            ReviewFileOpenFailure::MissingTarget
        );
        assert_eq!(
            open_for_review(&root, &nested_missing).unwrap_err(),
            ReviewFileOpenFailure::MissingTarget
        );
        assert_eq!(
            open_for_review(&root, &missing_parent).unwrap_err(),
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
            open_for_review(&fs::canonicalize(root.path()).unwrap(), &target).unwrap_err(),
            ReviewFileOpenFailure::CouldNotOpen
        );
    }
}
