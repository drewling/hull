use crate::StoreError;
use std::fs;
use std::path::{Path, PathBuf};

/// Verifies that a previously registered canonical project root still resolves to itself.
/// This check does not pin the directory or prevent replacement after it returns.
///
/// # Errors
/// Returns an error if the root is unavailable, no longer canonical, or not a directory.
pub fn validate_project_root(root: &Path) -> Result<(), StoreError> {
    let current = fs::canonicalize(root).map_err(|source| {
        StoreError::caused(
            StoreError::Project(crate::ProjectErrorKind::InvalidRoot),
            source,
        )
    })?;
    if current != root || !current.is_dir() {
        return Err(StoreError::Project(crate::ProjectErrorKind::InvalidRoot));
    }
    Ok(())
}

pub(super) fn canonical_project_root(path: &Path) -> Result<PathBuf, StoreError> {
    let root = fs::canonicalize(path).map_err(|source| {
        StoreError::caused(
            StoreError::Project(crate::ProjectErrorKind::InvalidSourcePath),
            source,
        )
    })?;
    if !root.is_dir() {
        return Err(StoreError::Project(
            crate::ProjectErrorKind::InvalidSourcePath,
        ));
    }
    Ok(root)
}
