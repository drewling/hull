use super::{GitHubSkillCandidate, github, github::VerifiedSkillPackage};
use std::{
    collections::HashSet,
    fs::{self, File, OpenOptions, Permissions},
    io::{self, Write},
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
    },
    path::{Path, PathBuf},
};

const DIRECTORY_MODE: libc::mode_t = 0o755;
const STAGING_MODE: libc::mode_t = 0o700;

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

pub(crate) fn install_package(
    destination_root: &Path,
    candidate: &GitHubSkillCandidate,
    package: VerifiedSkillPackage,
    expected_root: DirectoryIdentity,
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
    let stage_name = format!(".hull-skill-install-{}", uuid::Uuid::now_v7());
    let stage_name =
        std::ffi::CString::new(stage_name).map_err(|_| PackageInstallError::FilesystemFailure)?;
    let mut stage = create_stage(root, stage_name)?;
    for file in package.files {
        stage.write_file(&file)?;
    }
    stage.sync_directories()?;
    revalidate_destination(destination_root, &stage.root, &root_metadata)?;
    match rename_exclusive(&stage.root, &stage.stage_name, &target_name) {
        Ok(()) => {}
        Err(RenameFailure::Conflict) => return Err(PackageInstallError::Conflict),
        Err(RenameFailure::Unsupported) => {
            return Err(PackageInstallError::AtomicNoReplaceUnsupported);
        }
        Err(RenameFailure::Io) => return Err(PackageInstallError::FilesystemFailure),
    }
    stage.commit();
    if let Err(error) = stage.root.sync_all() {
        tracing::warn!(%error, "installed skill directory but could not sync its parent");
    }
    Ok(target_path)
}

struct StagingDirectory {
    root: File,
    stage_fd: File,
    stage_name: std::ffi::CString,
    created_files: Vec<Vec<String>>,
    created_directories: Vec<Vec<String>>,
    directory_set: HashSet<String>,
    committed: bool,
}

impl StagingDirectory {
    fn write_file(&mut self, package_file: &PackageFile) -> Result<(), PackageInstallError> {
        if !github::safe_git_path(&package_file.relative_path) {
            return Err(PackageInstallError::UnsafePackage);
        }
        let components: Vec<String> = package_file
            .relative_path
            .split('/')
            .map(str::to_owned)
            .collect();
        let (file_name, parent_components) = components
            .split_last()
            .ok_or(PackageInstallError::UnsafePackage)?;
        let parent = self.open_or_create_parent(parent_components)?;
        let file_name = std::ffi::CString::new(file_name.as_str())
            .map_err(|_| PackageInstallError::UnsafePackage)?;
        // SAFETY: `parent` is an owned directory descriptor and `file_name` is NUL-terminated.
        let descriptor = unsafe {
            libc::openat(
                parent.as_raw_fd(),
                file_name.as_ptr(),
                libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC,
                0o600,
            )
        };
        if descriptor < 0 {
            return Err(PackageInstallError::FilesystemFailure);
        }
        self.created_files.push(components);
        // SAFETY: `descriptor` was returned by `openat` and ownership is transferred exactly once.
        let mut file = unsafe { File::from_raw_fd(descriptor) };
        file.write_all(&package_file.bytes)
            .map_err(|_| PackageInstallError::FilesystemFailure)?;
        file.set_permissions(Permissions::from_mode(if package_file.executable {
            0o755
        } else {
            0o644
        }))
        .map_err(|_| PackageInstallError::FilesystemFailure)?;
        file.sync_all()
            .map_err(|_| PackageInstallError::FilesystemFailure)
    }

    fn open_or_create_parent(
        &mut self,
        components: &[String],
    ) -> Result<File, PackageInstallError> {
        let mut current = self
            .stage_fd
            .try_clone()
            .map_err(|_| PackageInstallError::FilesystemFailure)?;
        let mut relative = Vec::new();
        for component in components {
            relative.push(component.clone());
            let key = relative.join("/");
            let name = std::ffi::CString::new(component.as_str())
                .map_err(|_| PackageInstallError::UnsafePackage)?;
            if !self.directory_set.contains(&key) {
                // SAFETY: `current` is an owned directory descriptor and `name` is NUL-terminated.
                let result =
                    unsafe { libc::mkdirat(current.as_raw_fd(), name.as_ptr(), DIRECTORY_MODE) };
                if result == 0 {
                    self.directory_set.insert(key);
                    self.created_directories.push(relative.clone());
                } else if io::Error::last_os_error().raw_os_error() == Some(libc::EEXIST) {
                    return Err(PackageInstallError::UnsafePackage);
                } else {
                    return Err(PackageInstallError::FilesystemFailure);
                }
            }
            current = open_directory_at(&current, &name)
                .map_err(|_| PackageInstallError::UnsafePackage)?;
        }
        Ok(current)
    }

    fn sync_directories(&self) -> Result<(), PackageInstallError> {
        for path in self.created_directories.iter().rev() {
            let directory = open_relative_directory(&self.stage_fd, path)
                .map_err(|_| PackageInstallError::FilesystemFailure)?;
            directory
                .sync_all()
                .map_err(|_| PackageInstallError::FilesystemFailure)?;
        }
        self.stage_fd
            .sync_all()
            .map_err(|_| PackageInstallError::FilesystemFailure)
    }

    fn commit(&mut self) {
        self.committed = true;
    }

    fn cleanup(&self) -> io::Result<()> {
        for path in self.created_files.iter().rev() {
            remove_relative_entry(&self.stage_fd, path, false)?;
        }
        for path in self.created_directories.iter().rev() {
            remove_relative_entry(&self.stage_fd, path, true)?;
        }
        let stage_name = self.stage_name.as_c_str();
        // SAFETY: `root` is an owned directory descriptor and the stage name has no NUL bytes.
        let result = unsafe {
            libc::unlinkat(
                self.root.as_raw_fd(),
                stage_name.as_ptr(),
                libc::AT_REMOVEDIR,
            )
        };
        if result == 0 {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    }
}

impl Drop for StagingDirectory {
    fn drop(&mut self) {
        if !self.committed
            && let Err(error) = self.cleanup()
        {
            tracing::warn!(%error, "could not clean failed skill installation staging directory");
        }
    }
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

fn create_stage(
    root: File,
    stage_name: std::ffi::CString,
) -> Result<StagingDirectory, PackageInstallError> {
    // SAFETY: `root` is an owned directory descriptor and `stage_name` is NUL-terminated.
    let result = unsafe { libc::mkdirat(root.as_raw_fd(), stage_name.as_ptr(), STAGING_MODE) };
    if result != 0 {
        return Err(PackageInstallError::FilesystemFailure);
    }
    let stage_fd = match open_directory_at(&root, stage_name.as_c_str()) {
        Ok(directory) => directory,
        Err(_) => {
            // SAFETY: The just-created child is addressed relative to the same open parent.
            if unsafe { libc::unlinkat(root.as_raw_fd(), stage_name.as_ptr(), libc::AT_REMOVEDIR) }
                != 0
            {
                tracing::warn!(
                    error = %io::Error::last_os_error(),
                    "could not remove failed skill install staging directory"
                );
            }
            return Err(PackageInstallError::FilesystemFailure);
        }
    };
    Ok(StagingDirectory {
        root,
        stage_fd,
        stage_name,
        created_files: Vec::new(),
        created_directories: Vec::new(),
        directory_set: HashSet::new(),
        committed: false,
    })
}

fn open_directory_at(parent: &File, name: &std::ffi::CStr) -> io::Result<File> {
    // SAFETY: `parent` is an owned directory descriptor and `name` is NUL-terminated.
    let descriptor = unsafe {
        libc::openat(
            parent.as_raw_fd(),
            name.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if descriptor < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: `descriptor` was returned by `openat` and ownership is transferred exactly once.
    Ok(unsafe { File::from_raw_fd(descriptor) })
}

fn open_relative_directory(root: &File, path: &[String]) -> io::Result<File> {
    let mut current = root.try_clone()?;
    for component in path {
        let name = std::ffi::CString::new(component.as_str())
            .map_err(|_| io::Error::other("invalid path component"))?;
        current = open_directory_at(&current, name.as_c_str())?;
    }
    Ok(current)
}

fn remove_relative_entry(root: &File, path: &[String], directory: bool) -> io::Result<()> {
    let (name, parent_path) = path
        .split_last()
        .ok_or_else(|| io::Error::other("empty staging path"))?;
    let parent = open_relative_directory(root, parent_path)?;
    let name = std::ffi::CString::new(name.as_str())
        .map_err(|_| io::Error::other("invalid staging path"))?;
    // SAFETY: `parent` is an owned directory descriptor and `name` is NUL-terminated.
    let result = unsafe {
        libc::unlinkat(
            parent.as_raw_fd(),
            name.as_ptr(),
            if directory { libc::AT_REMOVEDIR } else { 0 },
        )
    };
    if result == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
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

#[cfg(target_os = "macos")]
fn rename_exclusive(
    root: &File,
    source: &std::ffi::CString,
    target: &std::ffi::CString,
) -> Result<(), RenameFailure> {
    // SAFETY: Both names are NUL-terminated and `root` is an owned directory descriptor.
    let result = unsafe {
        libc::renameatx_np(
            root.as_raw_fd(),
            source.as_ptr(),
            root.as_raw_fd(),
            target.as_ptr(),
            libc::RENAME_EXCL,
        )
    };
    if result == 0 {
        return Ok(());
    }
    match io::Error::last_os_error().raw_os_error() {
        Some(libc::EEXIST) => Err(RenameFailure::Conflict),
        Some(code)
            if [libc::EINVAL, libc::ENOTSUP, libc::EOPNOTSUPP, libc::ENOSYS].contains(&code) =>
        {
            Err(RenameFailure::Unsupported)
        }
        _ => Err(RenameFailure::Io),
    }
}

#[cfg(not(target_os = "macos"))]
fn rename_exclusive(
    _root: &File,
    _source: &std::ffi::CString,
    _target: &std::ffi::CString,
) -> Result<(), RenameFailure> {
    Err(RenameFailure::Unsupported)
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::{
        DirectoryIdentity, PackageFile, PackageInstallError, VerifiedSkillPackage,
        inspect_install_target, install_package,
    };
    use crate::skills::discovery::{GitHubSkillCandidate, GitHubSkillRepositoryId};
    use std::{fs, os::unix::fs::symlink, path::Path};

    #[test]
    fn staged_install_is_atomic_and_existing_package_is_never_replaced()
    -> Result<(), Box<dyn std::error::Error>> {
        let scratch = tempfile::tempdir()?;
        let root_path = scratch.path().join("skills");
        fs::create_dir(&root_path)?;
        let root = fs::canonicalize(root_path)?;
        let candidate = candidate();
        let original = b"---\nname: demo\ndescription: Demo\n---\noriginal";
        let installed_path = root.join("demo-skill");
        let root_identity = root_identity(&root)?;

        assert_eq!(
            install_package(&root, &candidate, package(original), root_identity),
            Ok(installed_path.clone())
        );
        assert_eq!(fs::read(installed_path.join("SKILL.md"))?, original);
        assert_eq!(
            fs::read(installed_path.join("resources/guide.md"))?,
            b"guide"
        );
        assert_eq!(fs::read_dir(&root)?.count(), 1);

        let replacement = b"---\nname: demo\ndescription: Demo\n---\nreplacement";
        assert_eq!(
            install_package(&root, &candidate, package(replacement), root_identity),
            Err(PackageInstallError::Conflict)
        );
        assert_eq!(fs::read(installed_path.join("SKILL.md"))?, original);
        assert_eq!(fs::read_dir(&root)?.count(), 1);
        Ok(())
    }

    #[test]
    fn failed_staging_cleans_only_its_private_temporary_directory()
    -> Result<(), Box<dyn std::error::Error>> {
        let scratch = tempfile::tempdir()?;
        let root_path = scratch.path().join("skills");
        fs::create_dir(&root_path)?;
        let root = fs::canonicalize(root_path)?;
        let root_identity = root_identity(&root)?;
        let outside = scratch.path().join("outside");
        let mut invalid_package = package(b"skill");
        invalid_package.files.push(PackageFile {
            relative_path: "../outside".into(),
            bytes: b"must not escape".to_vec(),
            executable: false,
        });

        assert_eq!(
            install_package(&root, &candidate(), invalid_package, root_identity),
            Err(PackageInstallError::UnsafePackage)
        );
        assert!(!outside.exists());
        assert_eq!(fs::read_dir(&root)?.count(), 0);
        Ok(())
    }

    #[test]
    fn replacing_the_previewed_root_is_rejected_before_staging()
    -> Result<(), Box<dyn std::error::Error>> {
        let scratch = tempfile::tempdir()?;
        let root = scratch.path().join("skills");
        fs::create_dir(&root)?;
        let root = fs::canonicalize(root)?;
        let root_identity = root_identity(&root)?;
        let moved_root = scratch.path().join("moved-skills");
        fs::rename(&root, &moved_root)?;
        fs::create_dir(&root)?;

        assert_eq!(
            install_package(&root, &candidate(), package(b"skill"), root_identity),
            Err(PackageInstallError::DestinationChanged)
        );
        assert_eq!(fs::read_dir(&root)?.count(), 0);
        assert_eq!(fs::read_dir(moved_root)?.count(), 0);
        Ok(())
    }

    #[test]
    fn destination_and_target_symlinks_are_not_followed() -> Result<(), Box<dyn std::error::Error>>
    {
        let scratch = tempfile::tempdir()?;
        let real_root = scratch.path().join("real-skills");
        fs::create_dir(&real_root)?;
        let real_root = fs::canonicalize(real_root)?;
        let root_identity = root_identity(&real_root)?;
        let linked_root = scratch.path().join("linked-skills");
        symlink(&real_root, &linked_root)?;
        assert_eq!(
            install_package(&linked_root, &candidate(), package(b"skill"), root_identity),
            Err(PackageInstallError::DestinationChanged)
        );
        assert_eq!(fs::read_dir(&real_root)?.count(), 0);

        let outside = scratch.path().join("outside");
        fs::create_dir(&outside)?;
        let sentinel = outside.join("sentinel");
        fs::write(&sentinel, b"preserve")?;
        let target = real_root.join("demo-skill");
        symlink(&outside, &target)?;
        assert_eq!(
            install_package(&real_root, &candidate(), package(b"skill"), root_identity),
            Err(PackageInstallError::Conflict)
        );
        assert!(fs::symlink_metadata(&target)?.file_type().is_symlink());
        assert_eq!(fs::read(sentinel)?, b"preserve");
        Ok(())
    }

    fn root_identity(path: &Path) -> Result<DirectoryIdentity, std::io::Error> {
        inspect_install_target(path, "demo-skill")
            .map(|(identity, _)| identity)
            .map_err(|error| {
                std::io::Error::other(format!("fixture destination inspection failed: {error:?}"))
            })
    }

    fn candidate() -> GitHubSkillCandidate {
        GitHubSkillCandidate {
            repository: GitHubSkillRepositoryId {
                owner: "example".into(),
                repo: "skills".into(),
            },
            commit_sha: "0".repeat(40),
            tree_sha: "1".repeat(40),
            directory_tree_sha: "2".repeat(40),
            skill_path: "collection/demo-skill".into(),
            skill_blob_sha: "3".repeat(40),
            name: "demo".into(),
            description: "Demo skill".into(),
            file_count: 2,
            total_bytes: 10,
        }
    }

    fn package(skill: &[u8]) -> VerifiedSkillPackage {
        VerifiedSkillPackage {
            files: vec![
                PackageFile {
                    relative_path: "SKILL.md".into(),
                    bytes: skill.to_vec(),
                    executable: false,
                },
                PackageFile {
                    relative_path: "resources/guide.md".into(),
                    bytes: b"guide".to_vec(),
                    executable: false,
                },
            ],
        }
    }
}
