#[cfg(unix)]
use hull_core::ProjectRelativePath;
use hull_core::{ContentHash, ProjectId, RunId, SeatId, SourceRevision};
#[cfg(unix)]
use rusqlite::{OptionalExtension, TransactionBehavior, params};
#[cfg(unix)]
use sha2::{Digest, Sha256};
#[cfg(unix)]
use std::path::Path;
use std::path::PathBuf;
#[cfg(unix)]
use std::{
    ffi::CString,
    fs::{self, File, OpenOptions},
    io::{self, Read, Seek, SeekFrom, Write},
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::{
            ffi::OsStrExt,
            fs::{MetadataExt, OpenOptionsExt},
        },
    },
};

#[cfg(unix)]
use crate::project_paths;
use crate::{Store, StoreError};

#[cfg(unix)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ProjectFileWriteError {
    InvalidPath,
    Conflict,
    Io,
}

/// Resolves a portable source and anchors its final mutation to the opened parent directory.
#[cfg(unix)]
struct OpenedProjectFileTarget {
    parent: File,
    leaf: CString,
}

#[cfg(unix)]
fn open_project_file_target(
    root: &Path,
    path: &ProjectRelativePath,
    create_parent: bool,
) -> Result<OpenedProjectFileTarget, ProjectFileWriteError> {
    let root = project_paths::canonical_project_root(root)
        .map_err(|_| ProjectFileWriteError::InvalidPath)?;
    let checked = project_paths::checked_target_path(&root, path, create_parent)
        .map_err(|_| ProjectFileWriteError::InvalidPath)?;
    let parent_path = checked
        .path
        .parent()
        .ok_or(ProjectFileWriteError::InvalidPath)?;
    let leaf = checked
        .path
        .file_name()
        .ok_or(ProjectFileWriteError::InvalidPath)?;
    let leaf = CString::new(leaf.as_bytes()).map_err(|_| ProjectFileWriteError::InvalidPath)?;
    let mut options = OpenOptions::new();
    options
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC);
    let parent = options
        .open(parent_path)
        .map_err(|_| ProjectFileWriteError::Conflict)?;
    let metadata = parent.metadata().map_err(|_| ProjectFileWriteError::Io)?;
    if metadata.dev() != checked.parent_device || metadata.ino() != checked.parent_inode {
        return Err(ProjectFileWriteError::Conflict);
    }
    Ok(OpenedProjectFileTarget { parent, leaf })
}

#[cfg(unix)]
fn atomic_replace_opened_file<R: Read>(
    target: &OpenedProjectFileTarget,
    expected_hash: Option<&ContentHash>,
    after: Option<R>,
) -> Result<Option<ContentHash>, ProjectFileWriteError> {
    let current = current_hash(&target.parent, &target.leaf)?;
    if current.as_ref().map(|(hash, _)| hash) != expected_hash {
        return Err(ProjectFileWriteError::Conflict);
    }
    let Some(after) = after else {
        if let Some(expected_hash) = expected_hash {
            delete_file_at(&target.parent, &target.leaf, expected_hash)?;
        }
        return Ok(None);
    };
    let permissions = current.map(|(_, permissions)| permissions);
    write_replacement(
        &target.parent,
        &target.leaf,
        expected_hash,
        permissions,
        after,
    )
}

#[cfg(unix)]
fn map_project_file_write_error(error: ProjectFileWriteError) -> StoreError {
    match error {
        ProjectFileWriteError::Conflict => {
            StoreError::Project(crate::ProjectErrorKind::SourceRevisionChanged)
        }
        ProjectFileWriteError::InvalidPath => {
            StoreError::Project(crate::ProjectErrorKind::InvalidSourcePath)
        }
        ProjectFileWriteError::Io => StoreError::Persistence(crate::PersistenceError::Io(
            io::Error::other("portable instruction atomic replacement failed"),
        )),
    }
}

#[cfg(unix)]
fn delete_file_at(
    parent: &File,
    leaf: &CString,
    expected_hash: &ContentHash,
) -> Result<(), ProjectFileWriteError> {
    if current_hash(parent, leaf)?.as_ref().map(|(hash, _)| hash) != Some(expected_hash) {
        return Err(ProjectFileWriteError::Conflict);
    }
    // SAFETY: parent is an open directory and leaf is NUL-terminated.
    if unsafe { libc::unlinkat(parent.as_raw_fd(), leaf.as_ptr(), 0) } != 0 {
        return Err(ProjectFileWriteError::Io);
    }
    Ok(())
}

#[cfg(unix)]
fn write_replacement<R: Read>(
    parent: &File,
    leaf: &CString,
    expected_hash: Option<&ContentHash>,
    permissions: Option<fs::Permissions>,
    mut after: R,
) -> Result<Option<ContentHash>, ProjectFileWriteError> {
    let (temporary_name, mut temporary) = create_temporary_file(parent)?;
    let result = (|| {
        io::copy(&mut after, &mut temporary).map_err(|_| ProjectFileWriteError::Io)?;
        temporary.flush().map_err(|_| ProjectFileWriteError::Io)?;
        if let Some(permissions) = permissions {
            temporary
                .set_permissions(permissions)
                .map_err(|_| ProjectFileWriteError::Io)?;
        }
        let (after_hash, _) = hash_open_file(&mut temporary)?;
        if current_hash(parent, leaf)?.as_ref().map(|(hash, _)| hash) != expected_hash {
            return Err(ProjectFileWriteError::Conflict);
        }
        install_temporary_file(parent, &temporary_name, &temporary, leaf, expected_hash)?;
        Ok(Some(after_hash))
    })();
    if result.is_err() {
        remove_temporary_file(parent, &temporary_name, &temporary);
    }
    result
}

#[cfg(unix)]
fn create_temporary_file(parent: &File) -> Result<(CString, File), ProjectFileWriteError> {
    let name = CString::new(format!(".hull-{}.tmp", SeatId::new()))
        .map_err(|_| ProjectFileWriteError::Io)?;
    // SAFETY: parent is an open directory and name is NUL-terminated. O_EXCL avoids collisions.
    let descriptor = unsafe {
        libc::openat(
            parent.as_raw_fd(),
            name.as_ptr(),
            libc::O_RDWR | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            0o666,
        )
    };
    if descriptor < 0 {
        return Err(ProjectFileWriteError::Io);
    }
    // SAFETY: openat returned a fresh descriptor and File assumes its ownership.
    let file = unsafe { File::from_raw_fd(descriptor) };
    Ok((name, file))
}

#[cfg(unix)]
fn install_temporary_file(
    parent: &File,
    temporary: &CString,
    temporary_file: &File,
    leaf: &CString,
    expected_hash: Option<&ContentHash>,
) -> Result<(), ProjectFileWriteError> {
    // macOS rename/link/unlink are name-based; checks catch prior swaps, not same-user races.
    verify_named_file_matches(parent, temporary, temporary_file)?;
    let result = if expected_hash.is_some() {
        // SAFETY: both names are NUL-terminated and relative to the same open directory.
        unsafe {
            libc::renameat(
                parent.as_raw_fd(),
                temporary.as_ptr(),
                parent.as_raw_fd(),
                leaf.as_ptr(),
            )
        }
    } else {
        // SAFETY: both names are NUL-terminated and relative to the same open directory.
        unsafe {
            libc::linkat(
                parent.as_raw_fd(),
                temporary.as_ptr(),
                parent.as_raw_fd(),
                leaf.as_ptr(),
                0,
            )
        }
    };
    if result != 0 {
        let error = io::Error::last_os_error();
        return if expected_hash.is_none() && error.kind() == io::ErrorKind::AlreadyExists {
            Err(ProjectFileWriteError::Conflict)
        } else {
            Err(ProjectFileWriteError::Io)
        };
    }
    if expected_hash.is_none() {
        remove_temporary_file(parent, temporary, temporary_file);
    }
    Ok(())
}

#[cfg(unix)]
fn remove_temporary_file(parent: &File, temporary: &CString, temporary_file: &File) {
    if verify_named_file_matches(parent, temporary, temporary_file).is_err() {
        tracing::warn!("temporary project write entry changed; leaving it untouched");
        return;
    }
    // SAFETY: parent is an open directory and temporary is NUL-terminated.
    if unsafe { libc::unlinkat(parent.as_raw_fd(), temporary.as_ptr(), 0) } != 0 {
        tracing::warn!("could not remove temporary project write");
    }
}

#[cfg(unix)]
fn open_named_file(parent: &File, name: &CString) -> Result<Option<File>, ProjectFileWriteError> {
    // SAFETY: parent is an open directory and name is NUL-terminated.
    let descriptor = unsafe {
        libc::openat(
            parent.as_raw_fd(),
            name.as_ptr(),
            libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC,
        )
    };
    if descriptor < 0 {
        let error = io::Error::last_os_error();
        return if error.kind() == io::ErrorKind::NotFound {
            Ok(None)
        } else if error.raw_os_error() == Some(libc::ELOOP) {
            Err(ProjectFileWriteError::Conflict)
        } else {
            Err(ProjectFileWriteError::Io)
        };
    }
    // SAFETY: openat returned a fresh descriptor and File assumes its ownership.
    Ok(Some(unsafe { File::from_raw_fd(descriptor) }))
}

#[cfg(unix)]
fn verify_named_file_matches(
    parent: &File,
    name: &CString,
    expected_file: &File,
) -> Result<(), ProjectFileWriteError> {
    // SAFETY: libc::stat is a plain C struct with no invalid bit patterns.
    let mut named_metadata: libc::stat = unsafe { std::mem::zeroed() };
    // SAFETY: parent is an open directory and name is NUL-terminated; fstatat fills the struct.
    let result = unsafe {
        libc::fstatat(
            parent.as_raw_fd(),
            name.as_ptr(),
            &mut named_metadata,
            libc::AT_SYMLINK_NOFOLLOW,
        )
    };
    if result != 0 {
        let error = io::Error::last_os_error();
        return if error.kind() == io::ErrorKind::NotFound {
            Err(ProjectFileWriteError::Conflict)
        } else {
            Err(ProjectFileWriteError::Io)
        };
    }
    let expected_metadata = expected_file
        .metadata()
        .map_err(|_| ProjectFileWriteError::Io)?;
    if named_metadata.st_dev as u64 != expected_metadata.dev()
        || named_metadata.st_ino as u64 != expected_metadata.ino()
    {
        return Err(ProjectFileWriteError::Conflict);
    }
    Ok(())
}

#[cfg(unix)]
fn hash_open_file(
    file: &mut File,
) -> Result<(ContentHash, fs::Permissions), ProjectFileWriteError> {
    let metadata = file.metadata().map_err(|_| ProjectFileWriteError::Io)?;
    if !metadata.is_file() {
        return Err(ProjectFileWriteError::InvalidPath);
    }
    file.seek(SeekFrom::Start(0))
        .map_err(|_| ProjectFileWriteError::Io)?;
    let mut digest = Sha256::new();
    let mut buffer = [0; 16 * 1024];
    loop {
        let count = file
            .read(&mut buffer)
            .map_err(|_| ProjectFileWriteError::Io)?;
        if count == 0 {
            break;
        }
        digest.update(buffer.get(..count).ok_or(ProjectFileWriteError::Io)?);
    }
    let value: String = digest
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let hash = ContentHash::new(value).map_err(|_| ProjectFileWriteError::Io)?;
    Ok((hash, metadata.permissions()))
}

#[cfg(unix)]
fn current_hash(
    parent: &File,
    name: &CString,
) -> Result<Option<(ContentHash, fs::Permissions)>, ProjectFileWriteError> {
    let Some(mut file) = open_named_file(parent, name)? else {
        return Ok(None);
    };
    hash_open_file(&mut file).map(Some)
}

/// Input for the lead seat's fixed-path portable instruction update.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ReplaceLeadSeatInstruction {
    pub project_root: PathBuf,
    pub project: ProjectId,
    pub run: RunId,
    pub expected_source: SourceRevision,
    pub before_bytes: Vec<u8>,
    pub bytes: Vec<u8>,
    pub owner: SeatId,
}

#[cfg(unix)]
impl Store {
    /// Compares the portable source before installation, atomically replaces its file, then
    /// commits the new source hash. A Store failure after replacement triggers a hash-checked
    /// compensation because the filesystem and SQLite cannot commit as one transaction.
    pub fn replace_lead_seat_instruction(
        &self,
        input: ReplaceLeadSeatInstruction,
    ) -> Result<ContentHash, StoreError> {
        let seat = input.owner;
        let source = input.expected_source;
        if ContentHash::sha256(&input.before_bytes) != source.content_hash {
            return Err(StoreError::Project(
                crate::ProjectErrorKind::SourceRevisionChanged,
            ));
        }
        let root = project_paths::canonical_project_root(&input.project_root)?;

        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            crate::validate_run_owner(&transaction, input.run, input.project, input.owner)?;
            validate_portable_source(
                &transaction,
                input.project,
                seat,
                &source.path,
                &source.content_hash,
            )?;
            transaction.commit()?;
            Ok(())
        })?;

        let file_target = open_project_file_target(&root, &source.path, false)
            .map_err(map_project_file_write_error)?;
        let after_hash = atomic_replace_opened_file(
            &file_target,
            Some(&source.content_hash),
            Some(std::io::Cursor::new(input.bytes.as_slice())),
        )
        .map_err(map_project_file_write_error)?
        .ok_or(StoreError::Project(
            crate::ProjectErrorKind::SourceRevisionChanged,
        ))?;

        let metadata = self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            crate::validate_run_owner(&transaction, input.run, input.project, input.owner)?;
            validate_portable_source(
                &transaction,
                input.project,
                seat,
                &source.path,
                &source.content_hash,
            )?;
            transaction.execute(
                "UPDATE portable_definition_sources SET content_hash=?3
                  WHERE project_id=?1 AND entity_kind='seat' AND entity_id=?2",
                params![
                    input.project.to_string(),
                    seat.to_string(),
                    after_hash.as_str()
                ],
            )?;
            transaction.commit()?;
            Ok(())
        });

        if let Err(error) = metadata {
            let restored = atomic_replace_opened_file(
                &file_target,
                Some(&after_hash),
                Some(std::io::Cursor::new(input.before_bytes.as_slice())),
            );
            if !matches!(restored, Ok(Some(ref hash)) if hash == &source.content_hash) {
                return Err(StoreError::Persistence(crate::PersistenceError::Io(
                    std::io::Error::other(
                        "portable instruction metadata failed and the file could not be safely restored",
                    ),
                )));
            }
            return Err(error);
        }

        Ok(after_hash)
    }
}

#[cfg(unix)]
fn validate_portable_source(
    transaction: &rusqlite::Transaction<'_>,
    project: ProjectId,
    seat: SeatId,
    path: &ProjectRelativePath,
    expected_hash: &ContentHash,
) -> Result<(), StoreError> {
    let current: Option<(String, String)> = transaction
        .query_row(
            "SELECT path,content_hash FROM portable_definition_sources
              WHERE project_id=?1 AND entity_kind='seat' AND entity_id=?2",
            params![project.to_string(), seat.to_string()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    match current {
        Some((current_path, current_hash))
            if current_path == path.as_str() && current_hash == expected_hash.as_str() =>
        {
            Ok(())
        }
        _ => Err(StoreError::Project(
            crate::ProjectErrorKind::SourceRevisionChanged,
        )),
    }
}

#[cfg(all(test, unix))]
mod tests;

#[cfg(not(unix))]
impl Store {
    /// Rejects atomic instruction writes until equivalent platform safeguards are available.
    pub fn replace_lead_seat_instruction(
        &self,
        _input: ReplaceLeadSeatInstruction,
    ) -> Result<ContentHash, StoreError> {
        Err(StoreError::UnsupportedPlatform(
            "atomic portable instruction replacement",
        ))
    }
}

#[cfg(all(test, not(unix)))]
mod unsupported_tests {
    use super::*;
    use hull_core::ProjectRelativePath;

    #[test]
    fn unsupported_instruction_replacement_leaves_file_and_store_unchanged() {
        let directory = tempfile::tempdir().unwrap();
        let project_root = directory.path().join("project");
        std::fs::create_dir(&project_root).unwrap();
        let source = project_root.join("lead.md");
        std::fs::write(&source, b"original instructions").unwrap();
        let store = Store::open(directory.path().join("hull.sqlite")).unwrap();
        let before_changes: i64 = store
            .with_connection(|connection| {
                Ok(connection.query_row("SELECT total_changes()", [], |row| row.get(0))?)
            })
            .unwrap();

        let result = store.replace_lead_seat_instruction(ReplaceLeadSeatInstruction {
            project_root: project_root.clone(),
            project: ProjectId::new(),
            run: RunId::new(),
            expected_source: SourceRevision::new(
                ProjectRelativePath::new("lead.md").unwrap(),
                ContentHash::sha256(b"original instructions"),
            ),
            before_bytes: b"original instructions".to_vec(),
            bytes: b"replacement instructions".to_vec(),
            owner: SeatId::new(),
        });

        assert!(matches!(result, Err(StoreError::UnsupportedPlatform(_))));
        assert_eq!(std::fs::read(&source).unwrap(), b"original instructions");
        assert_eq!(std::fs::read_dir(&project_root).unwrap().count(), 1);
        let after_changes: i64 = store
            .with_connection(|connection| {
                Ok(connection.query_row("SELECT total_changes()", [], |row| row.get(0))?)
            })
            .unwrap();
        assert_eq!(before_changes, after_changes);
    }
}
