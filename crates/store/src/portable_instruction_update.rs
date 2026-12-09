#[cfg(unix)]
use hull_core::ProjectRelativePath;
use hull_core::{ContentHash, ProjectId, RunId, SeatId, SourceRevision};
#[cfg(unix)]
use rusqlite::{OptionalExtension, TransactionBehavior, params};
#[cfg(unix)]
use std::path::Path;
use std::path::PathBuf;
#[cfg(unix)]
use std::{
    ffi::CString,
    fs::{File, OpenOptions},
    io,
    os::unix::{
        ffi::OsStrExt,
        fs::{MetadataExt, OpenOptionsExt},
    },
};

#[cfg(unix)]
use crate::{ProjectFileWriteError, project_paths, replace_in_directory};
use crate::{Store, StoreError};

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
        ProjectFileWriteError::UnsupportedPlatform => {
            StoreError::Persistence(crate::PersistenceError::Io(io::Error::new(
                io::ErrorKind::Unsupported,
                "portable instruction atomic replacement is unavailable on this platform",
            )))
        }
    }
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
        let after_hash = replace_in_directory(
            &file_target.parent,
            &file_target.leaf,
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
            let restored = replace_in_directory(
                &file_target.parent,
                &file_target.leaf,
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
