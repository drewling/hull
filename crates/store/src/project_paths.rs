use crate::{ProjectRelativePath, StoreError};
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

/// Verifies that a previously registered canonical project root still resolves to itself.
/// This check does not pin the directory or prevent replacement after it returns.
///
/// # Errors
/// Returns an error if the root is unavailable, no longer canonical, or not a directory.
pub fn validate_project_root(root: &Path) -> Result<(), StoreError> {
    let current = fs::canonicalize(root).map_err(|source| {
        StoreError::caused(
            StoreError::InvalidProjectInput(crate::ProjectInputKind::Root),
            source,
        )
    })?;
    if current != root || !current.is_dir() {
        return Err(StoreError::InvalidProjectInput(
            crate::ProjectInputKind::Root,
        ));
    }
    Ok(())
}

pub(super) fn canonical_project_root(path: &Path) -> Result<PathBuf, StoreError> {
    let root = fs::canonicalize(path).map_err(|source| {
        StoreError::caused(
            StoreError::ProjectSourceFile(crate::ProjectSourceFileErrorKind::InvalidPath),
            source,
        )
    })?;
    if !root.is_dir() {
        return Err(StoreError::ProjectSourceFile(
            crate::ProjectSourceFileErrorKind::InvalidPath,
        ));
    }
    Ok(root)
}

pub(super) struct CheckedProjectFilePath {
    pub(super) path: PathBuf,
    pub(super) parent_device: u64,
    pub(super) parent_inode: u64,
}

pub(super) fn checked_target_path(
    root: &Path,
    relative: &ProjectRelativePath,
    create_parent: bool,
) -> Result<CheckedProjectFilePath, StoreError> {
    let mut current = root.to_path_buf();
    let root_metadata = fs::symlink_metadata(root)?;
    if root_metadata.file_type().is_symlink() || !root_metadata.is_dir() {
        return Err(StoreError::ProjectSourceFile(
            crate::ProjectSourceFileErrorKind::InvalidPath,
        ));
    }
    let mut parent_device = root_metadata.dev();
    let mut parent_inode = root_metadata.ino();
    let components: Vec<_> = Path::new(relative.as_str()).components().collect();
    if components.is_empty() {
        return Err(StoreError::ProjectSourceFile(
            crate::ProjectSourceFileErrorKind::InvalidPath,
        ));
    }
    for (index, component) in components.iter().enumerate() {
        let std::path::Component::Normal(name) = component else {
            return Err(StoreError::ProjectSourceFile(
                crate::ProjectSourceFileErrorKind::InvalidPath,
            ));
        };
        current.push(name);
        let is_target = index + 1 == components.len();
        match fs::symlink_metadata(&current) {
            Ok(metadata) if metadata.file_type().is_symlink() => {
                return Err(StoreError::ProjectSourceFile(
                    crate::ProjectSourceFileErrorKind::InvalidPath,
                ));
            }
            Ok(metadata) if !is_target && !metadata.is_dir() => {
                return Err(StoreError::ProjectSourceFile(
                    crate::ProjectSourceFileErrorKind::InvalidPath,
                ));
            }
            Ok(metadata) if !is_target => {
                parent_device = metadata.dev();
                parent_inode = metadata.ino();
            }
            Ok(_) => {}
            Err(error)
                if error.kind() == std::io::ErrorKind::NotFound && !is_target && create_parent =>
            {
                match fs::create_dir(&current) {
                    Ok(()) => {}
                    Err(create_error)
                        if create_error.kind() == std::io::ErrorKind::AlreadyExists => {}
                    Err(create_error) => return Err(create_error.into()),
                }
                let metadata = fs::symlink_metadata(&current)?;
                if metadata.file_type().is_symlink() || !metadata.is_dir() {
                    return Err(StoreError::ProjectSourceFile(
                        crate::ProjectSourceFileErrorKind::InvalidPath,
                    ));
                }
                parent_device = metadata.dev();
                parent_inode = metadata.ino();
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound && !is_target => {
                return Err(StoreError::ProjectSourceFile(
                    crate::ProjectSourceFileErrorKind::InvalidPath,
                ));
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
    }
    Ok(CheckedProjectFilePath {
        path: current,
        parent_device,
        parent_inode,
    })
}
