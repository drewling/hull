//! Public reads use direct paths; mutations stay descriptor-relative.
use super::{RuntimeError, project_read_cause};
use crate::project_root::BoundProjectRoot;
use hull_core::ProjectRelativePath;
#[cfg(unix)]
use std::os::unix::fs::OpenOptionsExt;
use std::{
    fs::{File, OpenOptions},
    path::Path,
};

struct OpenFailure {
    error: RuntimeError,
}

#[cfg(unix)]
pub fn open(root: &Path, relative: &ProjectRelativePath) -> Result<File, RuntimeError> {
    open_inner(root, relative).map_err(|failure| failure.error)
}

#[cfg(unix)]
fn open_inner(root: &Path, relative: &ProjectRelativePath) -> Result<File, OpenFailure> {
    let root = BoundProjectRoot::open(root.to_path_buf()).map_err(|error| OpenFailure { error })?;
    open_bound_inner(&root, relative)
}

pub(crate) fn open_path(path: &Path) -> Result<File, RuntimeError> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    options.custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW); // Avoid FIFOs and symlink swaps.
    let file = options.open(path).map_err(project_read_cause)?;
    if !file.metadata().map_err(project_read_cause)?.is_file() {
        return Err(RuntimeError::ArtifactWrite);
    }
    Ok(file)
}

pub(crate) fn open_target_in_project(
    root: &BoundProjectRoot,
    path: &Path,
) -> Result<File, RuntimeError> {
    let relative = path
        .strip_prefix(root.path())
        .map_err(|_| RuntimeError::ArtifactWrite)?;
    let relative = relative.to_str().ok_or(RuntimeError::ArtifactWrite)?;
    let relative = ProjectRelativePath::new(relative).map_err(|_| RuntimeError::ArtifactWrite)?;
    open_bound(root, &relative)
}

pub(super) fn open_bound(
    root: &BoundProjectRoot,
    relative: &ProjectRelativePath,
) -> Result<File, RuntimeError> {
    open_bound_inner(root, relative).map_err(|failure| failure.error)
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
        })?;
    let flags = libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK;
    // SAFETY: name is NUL-terminated and directory owns a live descriptor.
    let descriptor = unsafe { libc::openat(directory.as_raw_fd(), name.as_ptr(), flags) };
    if descriptor < 0 {
        let error = std::io::Error::last_os_error();
        return Err(OpenFailure {
            error: project_read_cause(error),
        });
    }
    // SAFETY: successful openat returns a fresh descriptor transferred to File exactly once.
    let file = unsafe { File::from_raw_fd(descriptor) };
    let metadata = file.metadata().map_err(|error| OpenFailure {
        error: project_read_cause(error),
    })?;
    if !metadata.is_file() {
        return Err(OpenFailure {
            error: RuntimeError::ArtifactWrite,
        });
    }
    Ok(file)
}

#[cfg(all(test, unix))]
mod tests {
    use super::open_bound_inner;
    use hull_core::ProjectRelativePath;
    use std::{fs, os::unix::fs::symlink};

    #[test]
    fn bounded_read_rejects_parent_swapped_for_outside_symlink() {
        let scratch = tempfile::tempdir().unwrap();
        let root = scratch.path().join("project");
        let outside = scratch.path().join("outside");
        fs::create_dir(&root).unwrap();
        fs::create_dir(&outside).unwrap();
        fs::create_dir(root.join("inside")).unwrap();
        fs::write(root.join("inside/file.txt"), "inside").unwrap();
        fs::write(outside.join("file.txt"), "secret").unwrap();
        let root = fs::canonicalize(root).unwrap();
        let target = crate::project_root::file_tool_resolved_path(
            &root,
            std::path::Path::new("inside/file.txt"),
        )
        .unwrap();
        let relative =
            ProjectRelativePath::new(target.strip_prefix(&root).unwrap().to_str().unwrap())
                .unwrap();
        let bound = super::BoundProjectRoot::open(root.clone()).unwrap();
        fs::rename(root.join("inside"), root.join("moved")).unwrap();
        symlink(&outside, root.join("inside")).unwrap();
        assert!(super::open_bound(&bound, &relative).is_err());
        assert_eq!(
            fs::read_to_string(outside.join("file.txt")).unwrap(),
            "secret"
        );
    }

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
        let mut file = open_bound_inner(&bound, &path)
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
}
