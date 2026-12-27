use super::{GitHubSkillCandidate, github, github::VerifiedSkillPackage};
use std::{
    collections::HashSet,
    fs::{self, DirBuilder, File, OpenOptions, Permissions},
    io::{self, Write},
    os::{
        fd::AsRawFd,
        unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt},
    },
    path::{Path, PathBuf},
};

pub(crate) struct PackageFile {
    pub(crate) relative_path: String,
    pub(crate) bytes: Vec<u8>,
    pub(crate) executable: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum PackageInstallError {
    Conflict,
    AtomicNoReplaceUnsupported,
    UnsafePackage,
    DestinationUnavailable,
    DestinationChanged,
    FilesystemFailure,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct DirectoryIdentity {
    device: u64,
    inode: u64,
}

impl DirectoryIdentity {
    fn from_metadata(metadata: &fs::Metadata) -> Self {
        Self {
            device: metadata.dev(),
            inode: metadata.ino(),
        }
    }
}

/// Whether an install creates the skill directory or swaps in a newer copy of an existing one.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum InstallTarget {
    New,
    Replace,
}

pub(crate) fn install_package(
    destination_root: &Path,
    candidate: &GitHubSkillCandidate,
    package: VerifiedSkillPackage,
    expected_root: DirectoryIdentity,
    install_target: InstallTarget,
) -> Result<PathBuf, PackageInstallError> {
    let target_name = candidate
        .skill_path
        .rsplit('/')
        .next()
        .filter(|name| github::safe_git_path(name))
        .ok_or(PackageInstallError::UnsafePackage)?;
    let target_path = destination_root.join(target_name);
    let target_name =
        std::ffi::CString::new(target_name).map_err(|_| PackageInstallError::UnsafePackage)?;
    let root = open_destination_root(destination_root)
        .map_err(|_| PackageInstallError::DestinationChanged)?;
    let root_metadata = root
        .metadata()
        .map_err(|_| PackageInstallError::DestinationChanged)?;
    if DirectoryIdentity::from_metadata(&root_metadata) != expected_root {
        return Err(PackageInstallError::DestinationChanged);
    }
    // Private until it is renamed into place; dropping it removes a failed install.
    let stage = tempfile::Builder::new()
        .prefix(crate::skills::RESERVED_STAGING_DIRECTORY_PREFIX)
        .permissions(Permissions::from_mode(0o700))
        .tempdir_in(destination_root)
        .map_err(|_| PackageInstallError::FilesystemFailure)?;
    write_package(stage.path(), package)?;
    revalidate_destination(destination_root, &root, &root_metadata)?;
    let stage_name = stage
        .path()
        .file_name()
        .and_then(|name| std::ffi::CString::new(name.as_encoded_bytes()).ok())
        .ok_or(PackageInstallError::FilesystemFailure)?;
    match rename_stage(&root, &stage_name, &target_name, install_target) {
        Ok(()) => {}
        Err(RenameFailure::Conflict) => {
            return Err(match install_target {
                InstallTarget::New => PackageInstallError::Conflict,
                InstallTarget::Replace => PackageInstallError::DestinationChanged,
            });
        }
        Err(RenameFailure::Unsupported) => {
            return Err(PackageInstallError::AtomicNoReplaceUnsupported);
        }
        Err(RenameFailure::Io) => return Err(PackageInstallError::FilesystemFailure),
    }
    // The stage moved, or the swap left the previous copy under its name.
    let previous = stage.keep();
    if install_target == InstallTarget::Replace
        && let Err(error) = fs::remove_dir_all(&previous)
    {
        tracing::warn!(%error, path = %previous.display(), "updated skill but could not remove its previous copy");
    }
    if let Err(error) = root.sync_all() {
        tracing::warn!(%error, "installed skill directory but could not sync its parent");
    }
    Ok(target_path)
}

/// Writes and syncs every file, then every directory, into the empty stage.
fn write_package(stage: &Path, package: VerifiedSkillPackage) -> Result<(), PackageInstallError> {
    let mut directories = Vec::new();
    let mut seen = HashSet::new();
    for file in package.files {
        if !github::safe_git_path(&file.relative_path) {
            return Err(PackageInstallError::UnsafePackage);
        }
        let mut parents: Vec<_> = Path::new(&file.relative_path)
            .ancestors()
            .skip(1)
            .filter(|parent| !parent.as_os_str().is_empty())
            .collect();
        parents.reverse();
        for parent in parents {
            let directory = stage.join(parent);
            if seen.insert(directory.clone()) {
                // A name the volume treats as one already made is refused, not merged.
                DirBuilder::new()
                    .mode(0o755)
                    .create(&directory)
                    .map_err(|error| match error.kind() {
                        io::ErrorKind::AlreadyExists => PackageInstallError::UnsafePackage,
                        _ => PackageInstallError::FilesystemFailure,
                    })?;
                directories.push(directory);
            }
        }
        write_file(&stage.join(&file.relative_path), &file)
            .map_err(|_| PackageInstallError::FilesystemFailure)?;
    }
    for directory in directories
        .iter()
        .rev()
        .map(PathBuf::as_path)
        .chain([stage])
    {
        File::open(directory)
            .and_then(|directory| directory.sync_all())
            .map_err(|_| PackageInstallError::FilesystemFailure)?;
    }
    Ok(())
}

fn write_file(path: &Path, package_file: &PackageFile) -> io::Result<()> {
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)?;
    file.write_all(&package_file.bytes)?;
    file.set_permissions(Permissions::from_mode(if package_file.executable {
        0o755
    } else {
        0o644
    }))?;
    file.sync_all()
}

fn open_destination_root(path: &Path) -> Result<File, PackageInstallError> {
    let canonical =
        fs::canonicalize(path).map_err(|_| PackageInstallError::DestinationUnavailable)?;
    let metadata =
        fs::symlink_metadata(path).map_err(|_| PackageInstallError::DestinationUnavailable)?;
    if canonical != path || metadata.file_type().is_symlink() || !metadata.is_dir() {
        return Err(PackageInstallError::DestinationUnavailable);
    }
    let root = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(path)
        .map_err(|_| PackageInstallError::DestinationUnavailable)?;
    let root_identity = DirectoryIdentity::from_metadata(
        &root
            .metadata()
            .map_err(|_| PackageInstallError::DestinationUnavailable)?,
    );
    let current_path =
        fs::canonicalize(path).map_err(|_| PackageInstallError::DestinationUnavailable)?;
    let current_metadata =
        fs::metadata(path).map_err(|_| PackageInstallError::DestinationUnavailable)?;
    if current_path != path || DirectoryIdentity::from_metadata(&current_metadata) != root_identity
    {
        return Err(PackageInstallError::DestinationChanged);
    }
    Ok(root)
}

pub(crate) fn inspect_install_target(
    destination_root: &Path,
    target_name: &str,
) -> Result<(DirectoryIdentity, bool), PackageInstallError> {
    if !github::safe_git_path(target_name) || target_name.contains('/') {
        return Err(PackageInstallError::UnsafePackage);
    }
    let target_name =
        std::ffi::CString::new(target_name).map_err(|_| PackageInstallError::UnsafePackage)?;
    let root = open_destination_root(destination_root)?;
    let identity = DirectoryIdentity::from_metadata(
        &root
            .metadata()
            .map_err(|_| PackageInstallError::DestinationUnavailable)?,
    );
    let mut status = std::mem::MaybeUninit::<libc::stat>::uninit();
    // SAFETY: `root` is an owned directory descriptor and `target_name` is NUL-terminated.
    let result = unsafe {
        libc::fstatat(
            root.as_raw_fd(),
            target_name.as_ptr(),
            status.as_mut_ptr(),
            libc::AT_SYMLINK_NOFOLLOW,
        )
    };
    if result == 0 {
        return Ok((identity, true));
    }
    if io::Error::last_os_error().raw_os_error() == Some(libc::ENOENT) {
        Ok((identity, false))
    } else {
        Err(PackageInstallError::FilesystemFailure)
    }
}

fn revalidate_destination(
    path: &Path,
    original_root: &File,
    original_metadata: &fs::Metadata,
) -> Result<(), PackageInstallError> {
    let current =
        open_destination_root(path).map_err(|_| PackageInstallError::DestinationChanged)?;
    let current_metadata = current
        .metadata()
        .map_err(|_| PackageInstallError::DestinationUnavailable)?;
    let original_fd_metadata = original_root
        .metadata()
        .map_err(|_| PackageInstallError::DestinationUnavailable)?;
    if current_metadata.dev() != original_metadata.dev()
        || current_metadata.ino() != original_metadata.ino()
        || original_fd_metadata.dev() != original_metadata.dev()
        || original_fd_metadata.ino() != original_metadata.ino()
    {
        return Err(PackageInstallError::DestinationChanged);
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum RenameFailure {
    Conflict,
    Unsupported,
    Io,
}

/// Renames the stage onto a missing target, or atomically swaps it with an existing one.
#[cfg(target_os = "macos")]
fn rename_stage(
    root: &File,
    source: &std::ffi::CString,
    target: &std::ffi::CString,
    install_target: InstallTarget,
) -> Result<(), RenameFailure> {
    let flags = match install_target {
        InstallTarget::New => libc::RENAME_EXCL,
        InstallTarget::Replace => libc::RENAME_SWAP,
    };
    // SAFETY: Both names are NUL-terminated and `root` is an owned directory descriptor.
    let result = unsafe {
        libc::renameatx_np(
            root.as_raw_fd(),
            source.as_ptr(),
            root.as_raw_fd(),
            target.as_ptr(),
            flags,
        )
    };
    if result == 0 {
        return Ok(());
    }
    match io::Error::last_os_error().raw_os_error() {
        Some(libc::EEXIST | libc::ENOENT) => Err(RenameFailure::Conflict),
        Some(code)
            if [libc::EINVAL, libc::ENOTSUP, libc::EOPNOTSUPP, libc::ENOSYS].contains(&code) =>
        {
            Err(RenameFailure::Unsupported)
        }
        _ => Err(RenameFailure::Io),
    }
}

#[cfg(not(target_os = "macos"))]
fn rename_stage(
    _root: &File,
    _source: &std::ffi::CString,
    _target: &std::ffi::CString,
    _install_target: InstallTarget,
) -> Result<(), RenameFailure> {
    Err(RenameFailure::Unsupported)
}

#[cfg(all(test, target_os = "macos"))]
mod tests;
