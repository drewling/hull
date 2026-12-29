use std::{io, path::Path};

mod windows;

pub use windows::ProfileAclMigration;

/// Migrates an existing Windows profile after taking a verified private snapshot.
/// The caller must use an explicit offline maintenance command.
pub fn migrate_legacy_profile_acl(
    profile: &Path,
    backup_base: &Path,
) -> io::Result<ProfileAclMigration> {
    windows::migrate_legacy_profile_acl(profile, backup_base)
}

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
    windows::create_private_staging_file(parent, name)
}

/// Keeps a data-root directory and its ancestor chain pinned while a Runtime is active.
pub struct DataRootGuard {
    _pinned: windows::PinnedDataRoot,
}

impl DataRootGuard {
    /// Verifies that the pinned Windows directory has an owner-only inheritable ACL.
    ///
    /// # Errors
    /// Returns an error if the directory is shared or has an unsafe ACL.
    pub fn verify_private(&self) -> io::Result<()> {
        self._pinned.verify_private()
    }

    /// Verifies the root and every existing descendant before a managed update uses this profile.
    pub fn verify_private_tree(&self) -> io::Result<()> {
        self._pinned.verify_private_tree()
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
