use super::{InstallTarget, PackageFile, PackageInstallError};
use crate::{
    project_root::windows::{
        discard_unpublished_entry, file_identity, open_directory, open_project_path,
        publish_new_entry, valid_file_component,
    },
    skills::{
        RESERVED_STAGING_DIRECTORY_PREFIX,
        discovery::{
            GitHubSkillCandidate,
            github::{VerifiedSkillPackage, safe_git_path},
        },
    },
};
use cap_fs_ext::{FollowSymlinks, OpenOptionsFollowExt};
use cap_std::fs::{Dir, OpenOptions, OpenOptionsExt};
use std::{
    collections::HashSet,
    io::{self, Write},
    path::{Path, PathBuf},
};
use windows_sys::Win32::Storage::FileSystem::{
    DELETE, FILE_FLAG_BACKUP_SEMANTICS, FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_READ,
    SYNCHRONIZE,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
pub(crate) struct DirectoryIdentity(pub(crate) (u64, [u8; 16]));

pub(crate) fn inspect_install_target(
    destination_root: &Path,
    target_name: &str,
) -> Result<(DirectoryIdentity, bool), PackageInstallError> {
    validate_target_name(target_name)?;
    let destination = Destination::open(destination_root)?;
    Ok((destination.identity, destination.contains(target_name)?))
}

pub(crate) fn install_package(
    destination_root: &Path,
    candidate: &GitHubSkillCandidate,
    package: VerifiedSkillPackage,
    expected_root: DirectoryIdentity,
    install_target: InstallTarget,
) -> Result<PathBuf, PackageInstallError> {
    if install_target == InstallTarget::Replace {
        // Windows has no atomic directory swap here. Preserve the installed copy.
        return Err(PackageInstallError::AtomicNoReplaceUnsupported);
    }
    let target_name = candidate.skill_path.rsplit('/').next().unwrap_or_default();
    validate_target_name(target_name)?;
    if package.files.iter().any(|file| {
        !safe_git_path(&file.relative_path)
            || !file.relative_path.split('/').all(valid_file_component)
    }) {
        return Err(PackageInstallError::UnsafePackage);
    }
    let destination =
        Destination::open(destination_root).map_err(|_| PackageInstallError::DestinationChanged)?;
    if destination.identity != expected_root {
        return Err(PackageInstallError::DestinationChanged);
    }
    if destination.contains(target_name)? {
        return Err(PackageInstallError::Conflict);
    }
    let mut stage = StagingDirectory::new(&destination.root)?;
    for file in &package.files {
        stage.write_file(file)?;
    }
    // The destination and its ancestors stay open without delete sharing through the rename.
    // The source is the stage handle. NT rejects pre-existing names in the same parent.
    stage.publish(target_name)?;
    Ok(destination_root.join(target_name))
}

/// A complete candidate held under a private sibling name until a journal is durable.
pub(crate) struct PreparedReplacement {
    destination: Destination,
    stage: StagingDirectory,
    target: String,
    old_identity: DirectoryIdentity,
    new_identity: DirectoryIdentity,
}

impl PreparedReplacement {
    pub(crate) fn stage_dir(&self) -> &Dir {
        &self.stage.directory
    }
    /// Once the journal exists, leave the stage for restart recovery on failure.
    pub(crate) fn arm_recovery(&mut self) {
        self.stage.published = true;
    }
    pub(crate) fn old_identity(&self) -> DirectoryIdentity {
        self.old_identity
    }
    pub(crate) fn new_identity(&self) -> DirectoryIdentity {
        self.new_identity
    }
    pub(crate) fn stage_leaf(&self) -> &str {
        &self.stage.leaf
    }

    pub(crate) fn retire_old(&self, backup_leaf: &str) -> Result<(), PackageInstallError> {
        rename_matching_directory(
            &self.destination.root,
            &self.target,
            backup_leaf,
            self.old_identity,
        )
    }

    pub(crate) fn activate_new(&mut self) -> Result<(), PackageInstallError> {
        if self.destination.contains(&self.target)? {
            return Err(PackageInstallError::DestinationChanged);
        }
        self.stage.publish(&self.target)
    }
}

pub(crate) fn prepare_replacement(
    destination_root: &Path,
    candidate: &GitHubSkillCandidate,
    package: &VerifiedSkillPackage,
    expected_root: DirectoryIdentity,
    stage_leaf: &str,
) -> Result<PreparedReplacement, PackageInstallError> {
    let target = candidate.skill_path.rsplit('/').next().unwrap_or_default();
    validate_target_name(target)?;
    if package.files.iter().any(|file| {
        !safe_git_path(&file.relative_path)
            || !file.relative_path.split('/').all(valid_file_component)
    }) {
        return Err(PackageInstallError::UnsafePackage);
    }
    let destination =
        Destination::open(destination_root).map_err(|_| PackageInstallError::DestinationChanged)?;
    if destination.identity != expected_root {
        return Err(PackageInstallError::DestinationChanged);
    }
    let old_identity = identity_of_directory(&destination.root, target)?;
    let mut stage = StagingDirectory::new_named(&destination.root, stage_leaf)?;
    for file in &package.files {
        stage.write_file(file)?;
    }
    let new_identity = DirectoryIdentity(
        file_identity(
            &stage
                .directory
                .try_clone()
                .map_err(filesystem_failure)?
                .into_std_file(),
        )
        .map_err(filesystem_failure)?,
    );
    Ok(PreparedReplacement {
        destination,
        stage,
        target: target.to_owned(),
        old_identity,
        new_identity,
    })
}

pub(crate) fn rename_matching_directory(
    root: &Dir,
    from: &str,
    to: &str,
    expected: DirectoryIdentity,
) -> Result<(), PackageInstallError> {
    if validate_target_name(to).is_err() && !valid_private_transaction_name(to) {
        return Err(PackageInstallError::UnsafePackage);
    }
    if validate_target_name(from).is_err() && !valid_private_transaction_name(from) {
        return Err(PackageInstallError::UnsafePackage);
    }
    if root.symlink_metadata(to).is_ok() {
        return Err(PackageInstallError::Conflict);
    }
    let source = renameable_directory(root, from)?;
    let identity = DirectoryIdentity(file_identity(&source).map_err(filesystem_failure)?);
    if identity != expected {
        return Err(PackageInstallError::DestinationChanged);
    }
    publish_new_entry(&source, to).map_err(filesystem_failure)
}

pub(crate) fn valid_private_transaction_name(name: &str) -> bool {
    let Some(suffix) = name.strip_prefix(RESERVED_STAGING_DIRECTORY_PREFIX) else {
        return false;
    };
    valid_file_component(name)
        && uuid::Uuid::parse_str(suffix).is_ok_and(|id| id.hyphenated().to_string() == suffix)
}

pub(crate) fn identity_of_directory(
    root: &Dir,
    name: &str,
) -> Result<DirectoryIdentity, PackageInstallError> {
    let source = renameable_directory(root, name)?;
    Ok(DirectoryIdentity(
        file_identity(&source).map_err(filesystem_failure)?,
    ))
}

/// Remove an empty private transaction directory through the same checked handle.
/// A pathname replacement after the ID check cannot redirect this deletion.
pub(crate) fn delete_matching_empty_private_directory(
    root: &Dir,
    leaf: &str,
    expected: DirectoryIdentity,
) -> Result<(), PackageInstallError> {
    delete_matching_empty_private_directory_with_hook(root, leaf, expected, || {})
}

fn delete_matching_empty_private_directory_with_hook(
    root: &Dir,
    leaf: &str,
    expected: DirectoryIdentity,
    after_identity: impl FnOnce(),
) -> Result<(), PackageInstallError> {
    if !valid_private_transaction_name(leaf) {
        return Err(PackageInstallError::UnsafePackage);
    }
    let source = renameable_directory(root, leaf)?;
    if DirectoryIdentity(file_identity(&source).map_err(filesystem_failure)?) != expected {
        return Err(PackageInstallError::DestinationChanged);
    }
    after_identity();
    discard_unpublished_entry(&source).map_err(filesystem_failure)
}

fn renameable_directory(root: &Dir, name: &str) -> Result<std::fs::File, PackageInstallError> {
    if !root
        .entries()
        .map_err(filesystem_failure)?
        .any(|entry| entry.is_ok_and(|entry| entry.file_name() == name))
    {
        return Err(PackageInstallError::DestinationChanged);
    }
    let mut options = OpenOptions::new();
    options
        .read(true)
        .follow(FollowSymlinks::No)
        .access_mode(FILE_READ_ATTRIBUTES | DELETE | SYNCHRONIZE)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_DELETE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS);
    let source = root
        .open_with(name, &options)
        .map_err(filesystem_failure)?
        .into_std();
    let metadata = crate::project_root::windows::reject_reparse(
        source.metadata().map_err(filesystem_failure)?,
    )
    .map_err(filesystem_failure)?;
    if !metadata.is_dir() {
        return Err(PackageInstallError::DestinationChanged);
    }
    Ok(source)
}

fn validate_target_name(name: &str) -> Result<(), PackageInstallError> {
    if !safe_git_path(name)
        || !valid_file_component(name)
        || name
            .to_ascii_lowercase()
            .starts_with(RESERVED_STAGING_DIRECTORY_PREFIX)
    {
        return Err(PackageInstallError::UnsafePackage);
    }
    Ok(())
}

pub(crate) struct Destination {
    _ancestors: Vec<Dir>,
    root: Dir,
    identity: DirectoryIdentity,
}

impl Destination {
    pub(crate) fn open(path: &Path) -> Result<Self, PackageInstallError> {
        let unavailable = |_| PackageInstallError::DestinationUnavailable;
        let mut ancestors = open_project_path(path).map_err(unavailable)?;
        hull_store::validate_project_root(path)
            .map_err(|_| PackageInstallError::DestinationUnavailable)?;
        let root = ancestors
            .pop()
            .ok_or(PackageInstallError::DestinationUnavailable)?;
        let directory = root.try_clone().map_err(unavailable)?.into_std_file();
        let identity = DirectoryIdentity(file_identity(&directory).map_err(unavailable)?);
        Ok(Self {
            _ancestors: ancestors,
            root,
            identity,
        })
    }

    pub(crate) fn root(&self) -> &Dir {
        &self.root
    }
    pub(crate) fn identity(&self) -> DirectoryIdentity {
        self.identity
    }

    fn contains(&self, name: &str) -> Result<bool, PackageInstallError> {
        match self.root.symlink_metadata(name) {
            Ok(_) => Ok(true),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(_) => Err(PackageInstallError::FilesystemFailure),
        }
    }
}

struct StagingDirectory {
    leaf: String,
    directory: Dir,
    files: Vec<PathBuf>,
    directories: Vec<PathBuf>,
    created: HashSet<PathBuf>,
    published: bool,
}

impl StagingDirectory {
    fn new(root: &Dir) -> Result<Self, PackageInstallError> {
        let leaf = format!(
            "{RESERVED_STAGING_DIRECTORY_PREFIX}{}",
            uuid::Uuid::now_v7()
        );
        Self::new_named(root, &leaf)
    }

    fn new_named(root: &Dir, leaf: &str) -> Result<Self, PackageInstallError> {
        if !valid_private_transaction_name(leaf) {
            return Err(PackageInstallError::UnsafePackage);
        }
        let parent = root
            .try_clone()
            .map_err(filesystem_failure)?
            .into_std_file();
        let directory = hull_store::create_private_staging_directory(&parent, leaf)
            .map_err(filesystem_failure)?;
        Ok(Self {
            leaf: leaf.to_owned(),
            directory: Dir::from_std_file(directory),
            files: Vec::new(),
            directories: Vec::new(),
            created: HashSet::new(),
            published: false,
        })
    }

    fn write_file(&mut self, file: &PackageFile) -> Result<(), PackageInstallError> {
        let relative = Path::new(&file.relative_path);
        let leaf = relative
            .file_name()
            .ok_or(PackageInstallError::UnsafePackage)?;
        let components = relative
            .parent()
            .ok_or(PackageInstallError::UnsafePackage)?;
        let mut parent = self.directory.try_clone().map_err(filesystem_failure)?;
        let mut path = PathBuf::new();
        for part in components {
            path.push(part);
            if !self.created.contains(&path) {
                parent.create_dir(part).map_err(staging_entry_error)?;
                self.created.insert(path.clone());
                self.directories.push(path.clone());
            }
            parent = open_directory(&parent, Path::new(part), false).map_err(filesystem_failure)?;
        }
        let mut options = OpenOptions::new();
        options
            .write(true)
            .create_new(true)
            .follow(FollowSymlinks::No);
        let mut output = parent
            .open_with(leaf, &options)
            .map_err(staging_entry_error)?;
        self.files.push(relative.into());
        // Windows uses names and file associations instead of a POSIX executable permission bit.
        output.write_all(&file.bytes).map_err(filesystem_failure)?;
        output.sync_all().map_err(filesystem_failure)
    }

    fn publish(&mut self, target: &str) -> Result<(), PackageInstallError> {
        let directory = self
            .directory
            .try_clone()
            .map_err(filesystem_failure)?
            .into_std_file();
        publish_new_entry(&directory, target).map_err(|error| match error.raw_os_error() {
            Some(80 | 183) => PackageInstallError::Conflict,
            Some(1 | 50) => PackageInstallError::AtomicNoReplaceUnsupported,
            _ => PackageInstallError::FilesystemFailure,
        })?;
        self.published = true;
        Ok(())
    }

    fn cleanup(&self) -> io::Result<()> {
        for path in self.files.iter().rev() {
            self.directory.remove_file(path)?;
        }
        for path in self.directories.iter().rev() {
            self.directory.remove_dir(path)?;
        }
        discard_unpublished_entry(&self.directory.try_clone()?.into_std_file())
    }
}

impl Drop for StagingDirectory {
    fn drop(&mut self) {
        if !self.published
            && let Err(error) = self.cleanup()
        {
            tracing::warn!(%error, "could not clean failed skill installation staging directory");
        }
    }
}

fn filesystem_failure(_error: io::Error) -> PackageInstallError {
    PackageInstallError::FilesystemFailure
}

fn staging_entry_error(error: io::Error) -> PackageInstallError {
    if error.kind() == io::ErrorKind::AlreadyExists {
        PackageInstallError::UnsafePackage
    } else {
        filesystem_failure(error)
    }
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
