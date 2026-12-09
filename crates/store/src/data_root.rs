use std::{io, path::Path};

/// Creates a new owner-only directory in a pinned Windows parent and returns its publication handle.
///
/// # Errors
/// Returns an error if the name already exists or the directory cannot be created.
#[cfg(windows)]
pub fn create_private_staging_directory(
    parent: &std::fs::File,
    name: &str,
) -> io::Result<std::fs::File> {
    crate::cursor_signing::create_private_staging_directory(parent, name)
}

/// Exclusively opens a new file with a protected owner-only DACL in a pinned directory.
///
/// # Errors
/// Returns an error if the leaf already exists or the file cannot be created securely.
#[cfg(windows)]
pub fn create_private_staging_file(
    parent: &std::fs::File,
    name: &str,
) -> io::Result<std::fs::File> {
    crate::cursor_signing::create_private_staging_file(parent, name)
}

/// Keeps a data-root directory and its ancestor chain pinned while a Runtime is active.
pub struct DataRootGuard {
    #[cfg(windows)]
    _pinned: crate::cursor_signing::PinnedDataRoot,
}

impl DataRootGuard {
    /// Verifies that the pinned Windows directory has an owner-only inheritable ACL.
    ///
    /// # Errors
    /// Returns an error if the directory is shared or has an unsafe ACL.
    #[cfg(windows)]
    pub fn verify_private(&self) -> io::Result<()> {
        self._pinned.verify_private()
    }

    /// Clones the pinned Windows directory handle for child-relative I/O.
    ///
    /// Keep this guard alive while using the cloned handle so its ancestor handles continue to
    /// prevent path rebinding.
    #[cfg(windows)]
    pub fn try_clone_directory(&self) -> io::Result<std::fs::File> {
        self._pinned.try_clone_directory()
    }
}

/// Creates the data directory if needed and pins it without changing existing directory ACLs.
///
/// On Windows, missing directories are created with owner-only DACLs by walking the original path.
/// On other platforms this preserves the existing create-directory behavior.
///
/// # Errors
/// Returns an error if the path cannot be prepared or pinned safely.
pub fn prepare_data_root(path: &Path) -> io::Result<DataRootGuard> {
    #[cfg(windows)]
    {
        Ok(DataRootGuard {
            _pinned: crate::cursor_signing::prepare_data_root(path)?,
        })
    }
    #[cfg(not(windows))]
    {
        std::fs::create_dir_all(path)?;
        Ok(DataRootGuard {})
    }
}
