//! Public reads use direct paths; mutations stay descriptor-relative.
use super::{RuntimeError, project_read_cause};
use crate::project_root::{BoundProjectRoot, is_reparse_point, open_file_in_directory};
use hull_core::ProjectRelativePath;
#[cfg(unix)]
use std::os::unix::fs::OpenOptionsExt;
#[cfg(windows)]
use std::os::windows::fs::OpenOptionsExt;
use std::{
    fs::{File, OpenOptions},
    path::Path,
};

pub fn open(root: &Path, relative: &ProjectRelativePath) -> Result<File, RuntimeError> {
    let root = BoundProjectRoot::open(root.to_path_buf())?;
    open_bound_inner(&root, relative)
}

pub(crate) fn open_path(path: &Path) -> Result<File, RuntimeError> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    options.custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW); // Avoid FIFOs and symlink swaps.
    #[cfg(windows)]
    {
        use std::path::{Component, Prefix};
        use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;

        if let Some(Component::Prefix(prefix)) = path.components().next()
            && !matches!(
                prefix.kind(),
                Prefix::Disk(_)
                    | Prefix::VerbatimDisk(_)
                    | Prefix::UNC(_, _)
                    | Prefix::VerbatimUNC(_, _)
            )
        {
            return Err(RuntimeError::ArtifactWrite);
        }
        options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let file = options.open(path).map_err(project_read_cause)?;
    let metadata = file.metadata().map_err(project_read_cause)?;
    if !metadata.is_file() || is_reparse_point(&metadata) {
        return Err(RuntimeError::ArtifactWrite);
    }
    Ok(file)
}

fn open_bound_inner(
    root: &BoundProjectRoot,
    relative: &ProjectRelativePath,
) -> Result<File, RuntimeError> {
    let (directory, name) = root
        .open_parent(relative, false)
        .map_err(project_read_cause)?;
    let file = open_file_in_directory(&directory, &name).map_err(project_read_cause)?;
    if !file.metadata().map_err(project_read_cause)?.is_file() {
        return Err(RuntimeError::ArtifactWrite);
    }
    Ok(file)
}

#[cfg(all(test, unix))]
mod tests {
    use super::open_bound_inner;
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
        let mut file = open_bound_inner(&bound, &path).unwrap();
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

#[cfg(all(test, windows))]
mod windows_tests {
    use super::{BoundProjectRoot, open_bound_inner};
    use hull_core::ProjectRelativePath;
    use std::{fs, io::Read};

    #[test]
    fn a_bound_root_keeps_using_its_original_directory_after_rename() {
        let scratch = tempfile::tempdir().unwrap();
        let root = scratch.path().join("project");
        let moved = scratch.path().join("moved");
        fs::create_dir_all(root.join("child")).unwrap();
        fs::write(root.join("child/file.txt"), "original").unwrap();
        let bound = BoundProjectRoot::open(fs::canonicalize(&root).unwrap()).unwrap();
        fs::rename(&root, &moved).unwrap();
        fs::create_dir_all(root.join("child")).unwrap();
        fs::write(root.join("child/file.txt"), "replacement").unwrap();

        let relative = ProjectRelativePath::new("child/file.txt").unwrap();
        let mut file = open_bound_inner(&bound, &relative).unwrap();
        let mut content = String::new();
        file.read_to_string(&mut content).unwrap();
        assert_eq!(content, "original");
        assert!(bound.verify_current().is_err());

        let relative = ProjectRelativePath::new("new/child/file.txt").unwrap();
        bound.open_parent(&relative, true).unwrap();
        assert!(moved.join("new/child").is_dir());
        assert!(!root.join("new").exists());
    }
}
