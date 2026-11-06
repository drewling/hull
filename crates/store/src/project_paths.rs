use crate::{ProjectRelativePath, StoreError};
use std::fs;
use std::path::{Path, PathBuf};

pub(super) fn canonical_project_root(path: &Path) -> Result<PathBuf, StoreError> {
    let root = fs::canonicalize(path)
        .map_err(|source| StoreError::caused(StoreError::InvalidProjectFilePath, source))?;
    if !root.is_dir() {
        return Err(StoreError::InvalidProjectFilePath);
    }
    Ok(root)
}

pub(super) fn checked_target_path(
    root: &Path,
    relative: &ProjectRelativePath,
    create_parent: bool,
) -> Result<PathBuf, StoreError> {
    let mut current = root.to_path_buf();
    let components: Vec<_> = Path::new(relative.as_str()).components().collect();
    if components.is_empty() {
        return Err(StoreError::InvalidProjectFilePath);
    }
    for (index, component) in components.iter().enumerate() {
        let std::path::Component::Normal(name) = component else {
            return Err(StoreError::InvalidProjectFilePath);
        };
        current.push(name);
        let is_target = index + 1 == components.len();
        match fs::symlink_metadata(&current) {
            Ok(metadata) if metadata.file_type().is_symlink() => {
                return Err(StoreError::InvalidProjectFilePath);
            }
            Ok(metadata) if !is_target && !metadata.is_dir() => {
                return Err(StoreError::InvalidProjectFilePath);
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
                    return Err(StoreError::InvalidProjectFilePath);
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
    }
    Ok(current)
}
