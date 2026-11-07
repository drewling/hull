use super::{
    CheckpointArtifactReadError, PrivateArtifactIdentity, RuntimeError, artifact_write_cause,
};
use std::{
    ffi::{CString, OsStr},
    fs::{self, File},
    io::{Read, Write},
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::{
            ffi::OsStrExt,
            fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
        },
    },
    path::{Component, Path},
};

fn c_name(name: &OsStr) -> Result<CString, RuntimeError> {
    CString::new(name.as_bytes()).map_err(|_| RuntimeError::ArtifactWrite)
}

fn open_directory_at(parent: &File, name: &OsStr) -> Result<File, RuntimeError> {
    let name = c_name(name)?;
    let descriptor = unsafe {
        libc::openat(
            parent.as_raw_fd(),
            name.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if descriptor < 0 {
        return Err(artifact_write_cause(std::io::Error::last_os_error()));
    }
    Ok(unsafe { File::from_raw_fd(descriptor) })
}

fn check_private_directory(directory: &File) -> Result<(), RuntimeError> {
    use std::os::unix::fs::PermissionsExt;
    let metadata = directory.metadata().map_err(artifact_write_cause)?;
    if !metadata.is_dir()
        || metadata.uid() != unsafe { libc::geteuid() }
        || metadata.permissions().mode() & 0o077 != 0
    {
        return Err(RuntimeError::ArtifactWrite);
    }
    Ok(())
}

fn create_or_open_private_directory(parent: &File, name: &OsStr) -> Result<File, RuntimeError> {
    let name_c = c_name(name)?;
    if unsafe { libc::mkdirat(parent.as_raw_fd(), name_c.as_ptr(), 0o700) } != 0 {
        let error = std::io::Error::last_os_error();
        if error.kind() != std::io::ErrorKind::AlreadyExists {
            return Err(artifact_write_cause(error));
        }
    }
    let directory = open_directory_at(parent, name)?;
    check_private_directory(&directory)?;
    Ok(directory)
}

fn open_artifact_root(root: &Path) -> Result<(std::path::PathBuf, File), RuntimeError> {
    if !root.is_absolute() {
        return Err(RuntimeError::ArtifactWrite);
    }
    let canonical_root = fs::canonicalize(root).map_err(artifact_write_cause)?;
    let mut directory = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open("/")
        .map_err(artifact_write_cause)?;
    for component in canonical_root.components() {
        match component {
            Component::RootDir | Component::CurDir => {}
            Component::Normal(name) => {
                directory = open_directory_at(&directory, name)?;
            }
            Component::Prefix(_) | Component::ParentDir => {
                return Err(RuntimeError::ArtifactWrite);
            }
        }
    }
    Ok((canonical_root, directory))
}

fn open_or_create_temporary(parent: &File, name: &CString) -> Result<File, RuntimeError> {
    let descriptor = unsafe {
        libc::openat(
            parent.as_raw_fd(),
            name.as_ptr(),
            libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            0o600,
        )
    };
    if descriptor < 0 {
        return Err(artifact_write_cause(std::io::Error::last_os_error()));
    }
    Ok(unsafe { File::from_raw_fd(descriptor) })
}

fn inode(metadata: &fs::Metadata) -> (u64, u64) {
    (metadata.dev(), metadata.ino())
}

fn checkpoint_components(
    relative_path: &hull_core::ProjectRelativePath,
) -> Result<(Vec<std::ffi::OsString>, std::ffi::OsString), RuntimeError> {
    let components = Path::new(relative_path.as_str())
        .components()
        .map(|component| match component {
            Component::Normal(name) => Ok(name.to_os_string()),
            _ => Err(RuntimeError::ArtifactWrite),
        })
        .collect::<Result<Vec<_>, _>>()?;
    let (file_name, directories) = components.split_last().ok_or(RuntimeError::ArtifactWrite)?;
    Ok((directories.to_vec(), file_name.clone()))
}

fn open_directory_chain(
    mut directory: File,
    names: &[std::ffi::OsString],
    create: bool,
) -> Result<File, RuntimeError> {
    for name in names {
        directory = if create {
            create_or_open_private_directory(&directory, name)?
        } else {
            open_directory_at(&directory, name)?
        };
        check_private_directory(&directory)?;
    }
    Ok(directory)
}

fn open_private_file(directory: &File, name: &CString) -> Result<File, RuntimeError> {
    let descriptor = unsafe {
        libc::openat(
            directory.as_raw_fd(),
            name.as_ptr(),
            libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if descriptor < 0 {
        return Err(artifact_write_cause(std::io::Error::last_os_error()));
    }
    let file = unsafe { File::from_raw_fd(descriptor) };
    let metadata = file.metadata().map_err(artifact_write_cause)?;
    if !metadata.is_file()
        || metadata.uid() != unsafe { libc::geteuid() }
        || metadata.permissions().mode() & 0o777 != 0o600
    {
        return Err(RuntimeError::ArtifactWrite);
    }
    Ok(file)
}

fn existing_file_matches(
    directory: &File,
    name: &CString,
    expected: &[u8],
) -> Result<Option<(u64, u64)>, RuntimeError> {
    let mut existing = match open_private_file(directory, name) {
        Ok(file) => file,
        Err(RuntimeError::ArtifactWriteCause(source))
            if source
                .downcast_ref::<std::io::Error>()
                .is_some_and(|error| error.kind() == std::io::ErrorKind::NotFound) =>
        {
            return Ok(None);
        }
        Err(error) => return Err(error),
    };
    let metadata = existing.metadata().map_err(artifact_write_cause)?;
    let identity = inode(&metadata);
    let mut bytes = Vec::new();
    existing
        .read_to_end(&mut bytes)
        .map_err(artifact_write_cause)?;
    if bytes == expected {
        Ok(Some(identity))
    } else {
        Err(RuntimeError::ArtifactWrite)
    }
}

fn publish_file(
    directory: &File,
    file_name: &CString,
    bytes: &[u8],
    before_publish: impl FnOnce(),
) -> Result<(u64, u64), RuntimeError> {
    let temporary_name = CString::new(format!(".checkpoint-{}.tmp", hull_core::RunId::new()))
        .map_err(|_| RuntimeError::ArtifactWrite)?;
    let mut temporary = open_or_create_temporary(directory, &temporary_name)?;
    let result = (|| {
        temporary.write_all(bytes).map_err(artifact_write_cause)?;
        temporary.sync_all().map_err(artifact_write_cause)?;
        let temporary_identity = inode(&temporary.metadata().map_err(artifact_write_cause)?);
        before_publish();
        if unsafe {
            libc::linkat(
                directory.as_raw_fd(),
                temporary_name.as_ptr(),
                directory.as_raw_fd(),
                file_name.as_ptr(),
                0,
            )
        } != 0
        {
            let error = std::io::Error::last_os_error();
            if error.kind() == std::io::ErrorKind::AlreadyExists {
                if let Some(existing) = existing_file_matches(directory, file_name, bytes)? {
                    return Ok(existing);
                }
                return Err(RuntimeError::ArtifactWrite);
            }
            return Err(artifact_write_cause(error));
        }
        let published = open_private_file(directory, file_name)?;
        let published_identity = inode(&published.metadata().map_err(artifact_write_cause)?);
        if published_identity != temporary_identity {
            return Err(RuntimeError::ArtifactWrite);
        }
        Ok(published_identity)
    })();
    unsafe {
        libc::unlinkat(directory.as_raw_fd(), temporary_name.as_ptr(), 0);
    }
    directory.sync_all().map_err(artifact_write_cause)?;
    result
}

fn verify_reachable(
    artifact_root: &Path,
    directory_names: &[std::ffi::OsString],
    file_name: &CString,
    expected_hash: &hull_core::ContentHash,
    identity: PrivateArtifactIdentity,
) -> Result<(), RuntimeError> {
    let (canonical_root, root) = open_artifact_root(artifact_root)?;
    if inode(&root.metadata().map_err(artifact_write_cause)?)
        != (identity.root_device, identity.root_inode)
    {
        return Err(RuntimeError::ArtifactWrite);
    }
    let directory = open_directory_chain(root, directory_names, false)?;
    if inode(&directory.metadata().map_err(artifact_write_cause)?)
        != (identity.parent_device, identity.parent_inode)
    {
        return Err(RuntimeError::ArtifactWrite);
    }
    let mut file = open_private_file(&directory, file_name)?;
    if inode(&file.metadata().map_err(artifact_write_cause)?)
        != (identity.file_device, identity.file_inode)
    {
        return Err(RuntimeError::ArtifactWrite);
    }
    let mut actual = Vec::new();
    file.read_to_end(&mut actual)
        .map_err(artifact_write_cause)?;
    if &hull_core::ContentHash::sha256(&actual) != expected_hash {
        return Err(RuntimeError::ArtifactWrite);
    }
    let (reopened_root_path, reopened_root) = open_artifact_root(artifact_root)?;
    if canonical_root != reopened_root_path
        || inode(&reopened_root.metadata().map_err(artifact_write_cause)?)
            != (identity.root_device, identity.root_inode)
    {
        return Err(RuntimeError::ArtifactWrite);
    }
    Ok(())
}

fn private_identity(
    root: &File,
    parent: &File,
    file: &File,
) -> Result<PrivateArtifactIdentity, RuntimeError> {
    let (root_device, root_inode) = inode(&root.metadata().map_err(artifact_write_cause)?);
    let (parent_device, parent_inode) = inode(&parent.metadata().map_err(artifact_write_cause)?);
    let (file_device, file_inode) = inode(&file.metadata().map_err(artifact_write_cause)?);
    Ok(PrivateArtifactIdentity {
        root_device,
        root_inode,
        parent_device,
        parent_inode,
        file_device,
        file_inode,
    })
}

pub(super) fn write_beneath(
    artifact_root: &Path,
    relative_path: &hull_core::ProjectRelativePath,
    bytes: &[u8],
    after_parent_open: impl FnOnce(),
    before_publish: impl FnOnce(),
    after_publish: impl FnOnce(),
) -> Result<PrivateArtifactIdentity, RuntimeError> {
    let (directory_names, file_name) = checkpoint_components(relative_path)?;
    let (_root_path, root) = open_artifact_root(artifact_root)?;
    let directory = open_directory_chain(
        root.try_clone().map_err(artifact_write_cause)?,
        &directory_names,
        true,
    )?;
    check_private_directory(&directory)?;
    let file_name = c_name(&file_name)?;
    after_parent_open();
    let Some(existing_identity) = existing_file_matches(&directory, &file_name, bytes)? else {
        // Do not write into a directory which has already been detached from its configured root.
        let root_identity = inode(&root.metadata().map_err(artifact_write_cause)?);
        let parent_identity = inode(&directory.metadata().map_err(artifact_write_cause)?);
        verify_directory_reachable(
            artifact_root,
            &directory_names,
            root_identity,
            parent_identity,
        )?;
        let file_identity = publish_file(&directory, &file_name, bytes, before_publish)?;
        after_publish();
        let identity = private_identity_for_ids(root_identity, parent_identity, file_identity);
        verify_reachable(
            artifact_root,
            &directory_names,
            &file_name,
            &hull_core::ContentHash::sha256(bytes),
            identity,
        )?;
        directory.sync_all().map_err(artifact_write_cause)?;
        return Ok(identity);
    };
    // Existing content-addressed files are reusable only if the normal path still reaches
    // the same root, parent and file. The check is repeated by Runtime immediately before
    // the SQLite admission transaction.
    let identity = private_identity(
        &root,
        &directory,
        &open_private_file(&directory, &file_name)?,
    )?;
    if (identity.file_device, identity.file_inode) != existing_identity {
        return Err(RuntimeError::ArtifactWrite);
    }
    verify_reachable(
        artifact_root,
        &directory_names,
        &file_name,
        &hull_core::ContentHash::sha256(bytes),
        identity,
    )?;
    Ok(identity)
}

fn private_identity_for_ids(
    (root_device, root_inode): (u64, u64),
    (parent_device, parent_inode): (u64, u64),
    (file_device, file_inode): (u64, u64),
) -> PrivateArtifactIdentity {
    PrivateArtifactIdentity {
        root_device,
        root_inode,
        parent_device,
        parent_inode,
        file_device,
        file_inode,
    }
}

fn verify_directory_reachable(
    artifact_root: &Path,
    directory_names: &[std::ffi::OsString],
    root_identity: (u64, u64),
    parent_identity: (u64, u64),
) -> Result<(), RuntimeError> {
    let (_, root) = open_artifact_root(artifact_root)?;
    if inode(&root.metadata().map_err(artifact_write_cause)?) != root_identity {
        return Err(RuntimeError::ArtifactWrite);
    }
    let parent = open_directory_chain(root, directory_names, false)?;
    if inode(&parent.metadata().map_err(artifact_write_cause)?) != parent_identity {
        return Err(RuntimeError::ArtifactWrite);
    }
    Ok(())
}

mod read;

pub(super) fn read_beneath_classified(
    artifact_root: &Path,
    relative_path: &hull_core::ProjectRelativePath,
) -> Result<Option<Vec<u8>>, CheckpointArtifactReadError> {
    read::read_beneath_classified(artifact_root, relative_path)
}

fn is_not_found(error: &RuntimeError) -> bool {
    matches!(error, RuntimeError::ArtifactWriteCause(source)
        if source.downcast_ref::<std::io::Error>()
            .is_some_and(|io| io.kind() == std::io::ErrorKind::NotFound))
}

fn is_definitively_unsafe(error: &RuntimeError) -> bool {
    match error {
        RuntimeError::ArtifactWrite => true,
        RuntimeError::ArtifactWriteCause(source) => source
            .downcast_ref::<std::io::Error>()
            .and_then(std::io::Error::raw_os_error)
            .is_some_and(|code| code == libc::ELOOP || code == libc::ENOTDIR),
        _ => false,
    }
}

#[cfg(test)]
pub(super) fn read_beneath_with(
    artifact_root: &Path,
    relative_path: &hull_core::ProjectRelativePath,
    after_open: impl FnOnce(),
) -> Result<Option<Vec<u8>>, RuntimeError> {
    let (directory_names, file_name) = checkpoint_components(relative_path)?;
    let (_, root) = open_artifact_root(artifact_root).map_err(checkpoint_read_cause)?;
    let directory = match open_directory_chain(
        root.try_clone().map_err(checkpoint_read_cause)?,
        &directory_names,
        false,
    ) {
        Ok(directory) => directory,
        Err(RuntimeError::ArtifactWriteCause(source))
            if source
                .downcast_ref::<std::io::Error>()
                .is_some_and(|error| error.kind() == std::io::ErrorKind::NotFound) =>
        {
            return Ok(None);
        }
        Err(error) => return Err(checkpoint_read_cause(error)),
    };
    let file_name = c_name(&file_name).map_err(checkpoint_read_cause)?;
    let mut file = match open_private_file(&directory, &file_name) {
        Ok(file) => file,
        Err(RuntimeError::ArtifactWriteCause(source))
            if source
                .downcast_ref::<std::io::Error>()
                .is_some_and(|error| error.kind() == std::io::ErrorKind::NotFound) =>
        {
            return Ok(None);
        }
        Err(error) => return Err(checkpoint_read_cause(error)),
    };
    let identity = private_identity(&root, &directory, &file).map_err(checkpoint_read_cause)?;
    after_open();
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)
        .map_err(checkpoint_read_cause)?;
    verify_reachable(
        artifact_root,
        &directory_names,
        &file_name,
        &hull_core::ContentHash::sha256(&bytes),
        identity,
    )
    .map_err(checkpoint_read_cause)?;
    Ok(Some(bytes))
}

fn checkpoint_read_cause(error: impl std::error::Error + Send + Sync + 'static) -> RuntimeError {
    RuntimeError::ContextCheckpointUnavailableCause(Box::new(error))
}
