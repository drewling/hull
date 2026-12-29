use super::{
    DirectoryIdentity, GitHubSkillCandidate, InstallTarget, PackageInstallError,
    VerifiedSkillPackage, directory_identity, github,
};
use crate::project_root::is_reparse_point;
use hull_store::{
    ProjectFileWriteError, create_directory_in_directory, create_file_in_directory,
    create_private_staging_directory, delete_empty_directory, rename_new_directory_in_directory,
    validate_windows_leaf,
};
use std::{
    collections::HashMap,
    ffi::CString,
    fs::{self, File, OpenOptions},
    io::{self, Write},
    os::windows::fs::OpenOptionsExt,
    path::{Component, Path, PathBuf, Prefix},
};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ, FILE_SHARE_WRITE,
};

struct LockedDirectory {
    directory: File,
    _ancestors: Vec<File>,
}

impl LockedDirectory {
    /// Pins a drive or UNC directory chain, rejecting all reparse points.
    fn open(path: &Path) -> io::Result<Self> {
        let mut components = path.components();
        let Some(Component::Prefix(prefix)) = components.next() else {
            return Err(io::ErrorKind::InvalidInput.into());
        };
        if !matches!(
            prefix.kind(),
            Prefix::Disk(_)
                | Prefix::VerbatimDisk(_)
                | Prefix::UNC(_, _)
                | Prefix::VerbatimUNC(_, _)
        ) || !matches!(components.next(), Some(Component::RootDir))
        {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let mut current = PathBuf::from(prefix.as_os_str());
        current.push(r"\");
        let mut directory = lock_directory(&current)?;
        let mut ancestors = Vec::new();
        for component in components {
            let Component::Normal(name) = component else {
                return Err(io::ErrorKind::InvalidInput.into());
            };
            current.push(name);
            let child = lock_directory(&current)?;
            ancestors.push(directory);
            directory = child;
        }
        Ok(Self {
            directory,
            _ancestors: ancestors,
        })
    }

    fn file(&self) -> &File {
        &self.directory
    }
}

fn open_destination(path: &Path) -> Result<LockedDirectory, PackageInstallError> {
    let unavailable = PackageInstallError::DestinationUnavailable;
    let directory = LockedDirectory::open(path).map_err(|_| unavailable)?;
    if fs::canonicalize(path).map_err(|_| unavailable)? != path {
        return Err(unavailable);
    }
    Ok(directory)
}

fn lock_directory(path: &Path) -> io::Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_dir() || is_reparse_point(&metadata) {
        return Err(io::ErrorKind::NotADirectory.into());
    }
    Ok(file)
}

pub(crate) fn inspect_install_target(
    destination_root: &Path,
    target_name: &str,
) -> Result<(DirectoryIdentity, bool), PackageInstallError> {
    install_leaf(target_name)?;
    let destination = open_destination(destination_root)?;
    let exists = match fs::symlink_metadata(destination_root.join(target_name)) {
        Ok(_) => true,
        Err(error) if error.kind() == io::ErrorKind::NotFound => false,
        Err(_) => return Err(PackageInstallError::FilesystemFailure),
    };
    Ok((directory_identity(destination.file())?, exists))
}

pub(crate) fn install_package(
    destination_root: &Path,
    candidate: &GitHubSkillCandidate,
    package: VerifiedSkillPackage,
    expected_root: DirectoryIdentity,
    install_target: InstallTarget,
) -> Result<PathBuf, PackageInstallError> {
    if install_target == InstallTarget::Replace {
        // Windows cannot atomically swap two populated directories.
        return Err(PackageInstallError::AtomicNoReplaceUnsupported);
    }
    let target_name = candidate
        .skill_path
        .rsplit('/')
        .next()
        .ok_or(PackageInstallError::UnsafePackage)?;
    let target = install_leaf(target_name)?;
    let destination =
        open_destination(destination_root).map_err(|_| PackageInstallError::DestinationChanged)?;
    if directory_identity(destination.file())? != expected_root {
        return Err(PackageInstallError::DestinationChanged);
    }
    let stage_name = format!(
        "{}{}",
        crate::skills::RESERVED_STAGING_DIRECTORY_PREFIX,
        uuid::Uuid::now_v7()
    );
    let stage = create_private_staging_directory(destination.file(), &stage_name)
        .map_err(|_| PackageInstallError::FilesystemFailure)?;
    let result = write_package(&stage, package).and_then(|()| {
        rename_new_directory_in_directory(&target, &stage).map_err(|error| match error {
            ProjectFileWriteError::Conflict => PackageInstallError::Conflict,
            _ => PackageInstallError::FilesystemFailure,
        })
    });
    if result.is_err() {
        cleanup_stage(&stage, &destination_root.join(stage_name));
    }
    result.map(|()| destination_root.join(target_name))
}

fn install_leaf(name: &str) -> Result<CString, PackageInstallError> {
    if !github::safe_git_path(name) || name.contains('/') {
        return Err(PackageInstallError::UnsafePackage);
    }
    let name = CString::new(name).map_err(|_| PackageInstallError::UnsafePackage)?;
    validate_windows_leaf(&name).map_err(|_| PackageInstallError::UnsafePackage)?;
    Ok(name)
}

fn write_package(stage: &File, package: VerifiedSkillPackage) -> Result<(), PackageInstallError> {
    let mut directories: HashMap<&str, File> = HashMap::new();
    for file in &package.files {
        if !github::safe_git_path(&file.relative_path) {
            return Err(PackageInstallError::UnsafePackage);
        }
        let mut prefix = "";
        for (index, _) in file.relative_path.match_indices('/') {
            let directory = &file.relative_path[..index];
            if !directories.contains_key(directory) {
                let parent = directories.get(prefix).unwrap_or(stage);
                let name = install_leaf(directory[prefix.len()..].trim_start_matches('/'))?;
                let opened = create_directory_in_directory(parent, &name).map_err(create_error)?;
                directories.insert(directory, opened);
            }
            prefix = directory;
        }
        let parent = directories.get(prefix).unwrap_or(stage);
        let name = install_leaf(file.relative_path[prefix.len()..].trim_start_matches('/'))?;
        let mut staged_file = create_file_in_directory(parent, &name).map_err(create_error)?;
        staged_file
            .write_all(&file.bytes)
            .and_then(|()| staged_file.sync_all())
            .map_err(|_| PackageInstallError::FilesystemFailure)?;
    }
    Ok(())
}

fn create_error(error: io::Error) -> PackageInstallError {
    match error.kind() {
        io::ErrorKind::AlreadyExists
        | io::ErrorKind::NotADirectory
        | io::ErrorKind::IsADirectory => PackageInstallError::UnsafePackage,
        _ => PackageInstallError::FilesystemFailure,
    }
}

fn cleanup_stage(stage: &File, path: &Path) {
    // Both the stage and its ancestors deny delete sharing while the children are removed.
    let clear = || -> io::Result<()> {
        for entry in fs::read_dir(path)? {
            let entry = entry?;
            if entry.file_type()?.is_dir() {
                fs::remove_dir_all(entry.path())?;
            } else {
                fs::remove_file(entry.path())?;
            }
        }
        Ok(())
    };
    if clear().is_err() || delete_empty_directory(stage).is_err() {
        tracing::warn!(path = %path.display(), "could not remove failed skill staging directory");
    }
}
