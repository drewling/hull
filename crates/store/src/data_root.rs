use std::{io, path::Path};

mod windows;

/// Creates a new owner-only directory in a pinned Windows parent and returns its publication handle.
///
/// # Errors
/// Returns an error if the name already exists or the directory cannot be created.
pub fn create_private_staging_directory(
    parent: &std::fs::File,
    name: &str,
) -> io::Result<std::fs::File> {
    windows::create_private_staging_directory(parent, name)
}

/// Exclusively opens a new file with a protected owner-only DACL in a pinned directory.
///
/// # Errors
/// Returns an error if the leaf already exists or the file cannot be created securely.
pub fn create_private_staging_file(
    parent: &std::fs::File,
    name: &str,
) -> io::Result<std::fs::File> {
    windows::create_private_staging_file(parent, name, 0)
}

/// Keeps a data-root directory and its ancestor chain pinned while a Runtime is active.
pub struct DataRootGuard {
    _pinned: windows::PinnedDataRoot,
}

impl DataRootGuard {
    pub(crate) fn temporary_snapshot(&self, name: &str) -> io::Result<std::fs::File> {
        use windows_sys::Wdk::Storage::FileSystem::FILE_DELETE_ON_CLOSE;
        windows::create_private_staging_file(
            &self.try_clone_directory()?,
            name,
            FILE_DELETE_ON_CLOSE,
        )
    }

    /// Verifies that the pinned Windows directory has an owner-only inheritable ACL.
    ///
    /// # Errors
    /// Returns an error if the directory is shared or has an unsafe ACL.
    pub fn verify_private(&self) -> io::Result<()> {
        self._pinned.verify_private()
    }

    /// Checks only the SQLite database and any sidecars, relative to the pinned profile.
    ///
    /// # Errors
    /// Rejects missing databases, reparse points and non-private files.
    pub fn verify_database(&self, name: &str) -> io::Result<()> {
        self._pinned.verify_database(name)
    }

    /// Clones the pinned Windows directory handle for child-relative I/O.
    ///
    /// Keep this guard alive while using the cloned handle so its ancestor handles continue to
    /// prevent path rebinding.
    pub fn try_clone_directory(&self) -> io::Result<std::fs::File> {
        self._pinned.try_clone_directory()
    }
}

/// Creates the data directory if needed and pins it without changing existing directory ACLs.
///
/// Missing directories are created with owner-only DACLs by walking the original path.
///
/// # Errors
/// Returns an error if the path cannot be prepared or pinned safely.
pub fn prepare_data_root(path: &Path) -> io::Result<DataRootGuard> {
    Ok(DataRootGuard {
        _pinned: windows::prepare_data_root(path)?,
    })
}
